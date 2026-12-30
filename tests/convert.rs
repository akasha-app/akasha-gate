//! What a Gate that still judged for itself kept is carried over once.

mod support;

use akasha_gate_connector::error::GateError;
use akasha_gate_connector_slack::Slack;
use akasha_gate_core::{Gate, LedgerFilter, Settings};
use rusqlite::types::Value as Cell;
use rusqlite::{Connection, ffi, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use support::slack::{DIRECT, Workspace};
use support::*;

/// As the last version that judged laid it out.
const FORMAT_5: &str = "
CREATE TABLE settled (name TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE accounts (name TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE pins (
    connection TEXT NOT NULL, name TEXT NOT NULL, target TEXT NOT NULL,
    PRIMARY KEY (connection, name));
CREATE TABLE runs (
    id TEXT PRIMARY KEY, subject TEXT NOT NULL, opened INTEGER NOT NULL, closed INTEGER);
CREATE TABLE requests (
    id INTEGER PRIMARY KEY AUTOINCREMENT, subject TEXT NOT NULL, state TEXT NOT NULL,
    digest TEXT NOT NULL, connection TEXT NOT NULL, target TEXT NOT NULL,
    reference TEXT, sent_at INTEGER, open INTEGER NOT NULL, body TEXT NOT NULL);
CREATE INDEX requests_of_subject ON requests (subject, digest);
CREATE INDEX open_requests ON requests (open) WHERE open;
CREATE INDEX sent_requests ON requests (connection, sent_at);
CREATE TABLE keys (
    subject TEXT NOT NULL, key TEXT NOT NULL, digest TEXT NOT NULL, request INTEGER NOT NULL,
    PRIMARY KEY (subject, key));
CREATE TABLE contents (request INTEGER PRIMARY KEY, created INTEGER NOT NULL, body TEXT NOT NULL);
CREATE TABLE arrivals (
    n INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL,
    at INTEGER NOT NULL, account TEXT, target TEXT, body TEXT NOT NULL,
    droppable INTEGER NOT NULL);
CREATE TABLE words (
    subject TEXT NOT NULL, source TEXT NOT NULL, target TEXT, at INTEGER NOT NULL,
    kept INTEGER NOT NULL, text TEXT NOT NULL, named INTEGER NOT NULL DEFAULT 1,
    whose TEXT NOT NULL DEFAULT 'person', user TEXT, name TEXT, PRIMARY KEY (subject, source));
CREATE INDEX words_of_source ON words (source);
CREATE TABLE seen (
    id TEXT PRIMARY KEY, at INTEGER NOT NULL, account TEXT NOT NULL, position TEXT);
CREATE TABLE notices (
    n INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT UNIQUE, text TEXT NOT NULL, thread TEXT,
    mark TEXT NOT NULL, tried INTEGER NOT NULL, sent TEXT);
CREATE TABLE record (
    n INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, event TEXT NOT NULL,
    request INTEGER, entry TEXT NOT NULL);
CREATE INDEX record_of_request ON record (request, n);
CREATE TRIGGER record_is_only_added_to BEFORE UPDATE ON record
BEGIN SELECT RAISE(ABORT, 'the record is only added to'); END;
CREATE TRIGGER record_is_never_removed BEFORE DELETE ON record
BEGIN SELECT RAISE(ABORT, 'the record is only added to'); END;
CREATE TABLE left_as (
    connection TEXT NOT NULL, item TEXT NOT NULL, at INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY (connection, item));
PRAGMA user_version = 5;";

/// A folder as that version left it, with a connected account and its keys.
struct Old {
    workspace: Workspace,
    desk: Desk,
    connection: String,
    /// Tells the one message that was posted from every other.
    mark: String,
}

impl Old {
    async fn left() -> Self {
        let (workspace, desk, gate) = office().await;
        act(
            &gate,
            &run_for_task(&gate, "1"),
            say("a", "The proofs are dry."),
        )
        .await;
        gate.stop().await;
        drop(gate);
        let path = Self::path(&desk);
        let (account, mark): (String, String) = {
            let db = Connection::open(&path).unwrap();
            let one = |sql: &str| db.query_row(sql, [], |row| row.get(0)).unwrap();
            (
                one("SELECT body FROM accounts"),
                one("SELECT body ->> 'mark' FROM calls"),
            )
        };
        for ending in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ending}", path.display()));
        }
        let db = Connection::open(&path).unwrap();
        db.execute_batch(FORMAT_5).unwrap();
        db.execute("INSERT INTO accounts VALUES ('studio', ?1)", [&account])
            .unwrap();
        let account: Value = serde_json::from_str(&account).unwrap();
        Self {
            workspace,
            desk,
            connection: account["connection"].as_str().unwrap().into(),
            mark,
        }
    }

    fn path(desk: &Desk) -> PathBuf {
        desk.dir.path().join("data/gate.sqlite3")
    }

    fn db(&self) -> Connection {
        Connection::open(Self::path(&self.desk)).unwrap()
    }

    fn request(&self, id: i64, state: &str, mark: &str) {
        let at = "2026-12-19T09:00:00Z";
        let body = json!({
            "subject": "task:12", "entrance": "run:r", "account": "studio",
            "connection": self.connection, "action": "message.post", "as": "app",
            "summary": "Post a message", "target": { "id": DIRECT, "name": "person" },
            "thread": null, "reach": null, "class": "reaching", "notifies": ["Mika (UMIKA)"],
            "reason": "to tell them", "editable": true, "judged": null, "state": state,
            "why": null, "decided": null, "decided_at": null, "outcome": null, "mark": mark,
            "digest": format!("d{id}"), "created": at, "updated": at,
            "expires": "2026-12-20T09:00:00Z", "sent_at": (state == "sending").then_some(at),
            "round": 1, "unattended": false, "looked": false, "lifted": false,
            "earlier": null, "goes_on": true,
        });
        let content = json!({ "shows": format!("text {id}"), "before": null,
                              "payload": { "text": "The proofs are dry." } });
        let db = self.db();
        db.execute(
            "INSERT INTO requests (id, subject, state, digest, connection, target, open, body)
             VALUES (?1, 'task:12', ?2, ?3, ?4, 'D1', 1, ?5)",
            params![
                id,
                state,
                format!("d{id}"),
                self.connection,
                body.to_string()
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO contents VALUES (?1, 0, ?2)",
            params![id, content.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO keys VALUES ('task:12', ?1, ?2, ?3)",
            params![format!("k{id}"), format!("d{id}"), id],
        )
        .unwrap();
    }

    fn arrival(&self, id: &str, body: Value) {
        self.arrival_of(id, Some("studio"), body);
    }

    fn arrival_of(&self, id: &str, account: Option<&str>, body: Value) {
        self.db()
            .execute(
                "INSERT INTO arrivals (id, at, account, target, body, droppable)
                 VALUES (?1, 1797671857000, ?2, NULL, ?3, 0)",
                params![id, account, body.to_string()],
            )
            .unwrap();
    }
}

fn call(gate: &Gate, id: i64) -> Value {
    shown(gate, &json!({ "id": id.to_string() }))
}

#[tokio::test]
async fn what_waited_for_an_answer_expires_and_the_receiver_hears_of_it() {
    let old = Old::left().await;
    for (id, state) in [(1, "judging"), (2, "waiting"), (3, "approved"), (4, "done")] {
        old.request(id, state, "nothing");
    }
    let gate = old.desk.gate().await;
    for id in 1..=3 {
        let call = call(&gate, id);
        assert_eq!(
            (&call["state"], &call["code"]),
            (&json!("failed"), &json!("expired"))
        );
        assert_eq!(call["tool"], "message.post");
        assert_eq!(call["said"]["key"], format!("k{id}"));
    }
    assert_eq!(call(&gate, 4)["state"], "done");
    let arrived = arrivals(&gate).await;
    let told: Vec<_> = arrived
        .iter()
        .map(|one| {
            (
                one["kind"].clone(),
                one["body"]["call"].clone(),
                one["body"]["code"].clone(),
            )
        })
        .collect();
    let of = |id: &str| (json!("outcome"), json!(id), json!("expired"));
    assert_eq!(told, [of("1"), of("2"), of("3")]);
    assert_eq!(arrived[0]["body"]["goes_on"], true);
    // Nothing of it is done after all, and the next call has a number of its own.
    a_while().await;
    assert_eq!(old.workspace.texts(DIRECT), ["The proofs are dry."]);
    let next = act(&gate, &run_for_task(&gate, "12"), say("new", "hello")).await;
    assert_eq!(next["id"], "5");
}

#[tokio::test]
async fn an_end_nobody_confirmed_tells_all_that_is_known_of_its_call() {
    let old = Old::left().await;
    old.request(1, "failed", "nothing");
    let at = "2026-12-19T09:00:00Z";
    // The account was known by its name alone.
    old.arrival_of(
        "request:1:failed",
        None,
        json!({ "kind": "outcome", "at": at, "request": 1, "subject": "task:12",
                "account": "studio", "action": "message.post",
                "target": { "id": DIRECT, "name": "person" }, "state": "failed",
                "why": "channel_gone", "decided": null, "reference": null, "changed": false,
                "goes_on": true, "told": false }),
    );
    let gate = old.desk.gate().await;
    let told = outcome(&gate).await;
    assert_eq!(
        told["account"],
        json!({ "id": old.connection, "name": "studio" })
    );
    assert_eq!(told["service"], "slack");
    assert_eq!(told["provenance"]["call"], "1");
    let (body, call) = (&told["body"], call(&gate, 1));
    assert_eq!(body["key"], "k1");
    assert_eq!(body["caller"], call["caller"]);
    assert_eq!(body["caller"]["subject"], "task:12");
    assert_eq!(body["code"], "channel_gone");
    assert_eq!(body["state"], "failed");
}

#[tokio::test]
async fn what_was_being_sent_is_looked_for_and_not_sent_again() {
    let old = Old::left().await;
    old.request(1, "sending", &old.mark);
    old.request(2, "sending", "never-posted");
    let gate = old.desk.gate().await;
    until_state(&gate, &json!({ "id": "1" }), "done").await;
    let lost = |one: &Value| one["body"]["call"] == "2" && one["body"]["state"] == "unknown";
    arrival(&gate, lost).await;
    assert_eq!(old.workspace.texts(DIRECT), ["The proofs are dry."]);
}

#[tokio::test]
async fn what_may_have_been_done_before_is_named_by_the_same_call_made_anew() {
    let old = Old::left().await;
    old.request(1, "unknown", "never-posted");
    let payload = json!({ "channel": DIRECT, "thread": null, "text": "The proofs are dry." });
    let named = json!([old.connection, "message.post", DIRECT, payload]).to_string();
    let digest: String = Sha256::digest(named.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    old.db()
        .execute("UPDATE requests SET digest = ?1", [&digest])
        .unwrap();
    let sql = "UPDATE requests SET body = json_set(body, '$.digest', ?1)";
    old.db().execute(sql, [&digest]).unwrap();
    let gate = old.desk.gate().await;
    until_state(&gate, &json!({ "id": "1" }), "unknown").await;
    let run = run_for_task(&gate, "12");
    let again = act(&gate, &run, say("another", "The proofs are dry.")).await;
    assert_eq!(
        (&again["earlier"], &again["state"]),
        (&json!("1"), &json!("done"))
    );
}

#[tokio::test]
async fn the_ledger_and_what_nobody_confirmed_go_over_and_the_runs_end() {
    let old = Old::left().await;
    old.arrival(
        "studio:D1:1.2",
        json!({ "kind": "message", "at": "2026-12-19T09:00:00Z", "ts": "1.2", "channel": "D1",
                "thread": "1.2", "conversation": "studio/D1/1.2", "user": "URIN",
                "by": "person", "mentions": false, "direct": true, "person": true,
                "text": "Do not forget this", "material": [] }),
    );
    old.db()
        .execute_batch(
            "INSERT INTO runs VALUES ('r', 'task:12', 0, NULL);
             INSERT INTO record (at, event, request, entry) VALUES (0, 'connected', NULL, '{}');",
        )
        .unwrap();
    let gate = old.desk.gate().await;
    let words = arrival_of(&gate, "Do not forget this").await;
    assert_eq!(words["id"], "studio:D1:1.2");
    assert_eq!(words["provenance"]["who"], "person");
    assert_eq!(words["provenance"]["user"], "URIN");
    assert_eq!(words["body"]["conversation"], "studio/D1/1.2");
    confirm(&gate, &words);
    let (ledger, more) = gate.ledger(LedgerFilter::default()).unwrap();
    assert!(!more);
    assert_eq!(ledger[0].event, "connected");
    assert!(
        ledger
            .iter()
            .any(|one| one.event == "run_closed" && one.detail["run"] == "r")
    );
    // It happens once.
    let gate = old.desk.again(gate).await;
    assert!(said(&gate).await.is_empty());
}

#[tokio::test]
async fn the_names_the_rules_rest_on_are_left_beside_them() {
    let old = Old::left().await;
    let rules = "[[rule]]\ndecision = \"never\"\n";
    old.desk.write("rules.toml", rules);
    old.desk.write("policy.md", "Be kind.");
    old.db()
        .execute_batch("INSERT INTO pins VALUES ('c1', '#proofs', 'C1'), ('c1', '#payroll', 'C2')")
        .unwrap();
    let gate = old.desk.gate().await;
    let read = |name: &str| std::fs::read_to_string(old.desk.dir.path().join(name)).unwrap();
    let names: Value = serde_json::from_str(&read("rules-names.json")).unwrap();
    assert_eq!(
        names,
        json!([{ "connection": "c1", "name": "#payroll", "id": "C2" },
               { "connection": "c1", "name": "#proofs", "id": "C1" }])
    );
    assert_eq!(
        (read("rules.toml").as_str(), read("policy.md").as_str()),
        (rules, "Be kind.")
    );
    // Whoever took them over can remove them for good.
    std::fs::remove_file(old.desk.dir.path().join("rules-names.json")).unwrap();
    let _gate = old.desk.again(gate).await;
    assert!(!old.desk.dir.path().join("rules-names.json").exists());
}

#[tokio::test]
async fn carrying_over_that_does_not_come_to_its_end_leaves_everything_as_it_was() {
    let old = Old::left().await;
    old.request(1, "waiting", "nothing");
    old.request(2, "waiting", "nothing");
    let body: String = old
        .db()
        .query_row("SELECT body FROM requests WHERE id = 2", [], |row| {
            row.get(0)
        })
        .unwrap();
    let set = |body: &str| {
        let sql = "UPDATE requests SET body = ?1 WHERE id = 2";
        old.db().execute(sql, [body]).unwrap();
    };
    set("not readable");
    let failed = Gate::start(old.desk.settings()).await.err().unwrap();
    assert!(matches!(failed, GateError::Storage(_)), "{failed}");
    let one = |sql: &str| {
        old.db()
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(one("PRAGMA user_version"), 5);
    assert_eq!(one("SELECT count(*) FROM requests"), 2);
    assert_eq!(
        one("SELECT count(*) FROM sqlite_master WHERE name = 'calls'"),
        0
    );

    set(&body);
    let gate = old.desk.gate().await;
    assert_eq!(arrivals(&gate).await.len(), 2);
}

#[tokio::test]
async fn a_gate_that_forgot_what_was_disconnected_is_carried_over_and_remembers() {
    let (_workspace, desk, gate) = office().await;
    let account = gate.accounts().remove(0);
    gate.stop().await;
    drop(gate);
    let db = Connection::open(Old::path(&desk)).unwrap();
    db.execute_batch("DROP TABLE ended_accounts; PRAGMA user_version = 7;")
        .unwrap();
    let gate = desk.gate().await;
    let connected = gate.accounts().remove(0);
    assert_eq!((&connected.id, connected.ended), (&account.id, None));
    let gone = gate.disconnect(&account.id, akasha_gate_core::Confirmed::by_the_person());
    assert!(gone.await.unwrap());
    let ended = gate.accounts().remove(0);
    assert_eq!(ended.id, account.id);
    assert!(ended.ended.is_some());
}

#[tokio::test]
async fn a_gate_that_let_in_only_runs_is_carried_over_and_can_let_an_ai_in() {
    let (workspace, desk, gate) = office().await;
    act(&gate, &run_for_task(&gate, "1"), say("a", "Dry.")).await;
    let account = gate.accounts().remove(0).id;
    gate.stop().await;
    drop(gate);
    let db = Connection::open(Old::path(&desk)).unwrap();
    db.execute_batch("DROP TABLE ais; DROP TABLE ended_accounts; PRAGMA user_version = 6;")
        .unwrap();
    let gate = desk.gate().await;
    let version = "PRAGMA user_version";
    let version: i64 = db.query_row(version, [], |row| row.get(0)).unwrap();
    assert_eq!(version, 8);
    assert_eq!(gate.accounts().remove(0).id, account);
    assert_eq!(call(&gate, 1)["state"], "done");
    assert!(gate.ais().is_empty());
    let post = support::ai::tools_of(&gate, "studio", &["message.post"]);
    let ai = support::ai::let_in(&gate, "Helper", post);
    let gate = desk.again(gate).await;
    assert_eq!(gate.ais().len(), 1);
    act(&gate, &ai, say("b", "Wet.")).await;
    assert_eq!(workspace.texts(DIRECT), ["Dry.", "Wet."]);
}

/// Kills this process as SQLite begins the statement of this number, on
/// whichever connection. Before a statement is after the one before it, so
/// that this is between any two of them.
fn die_at_statement(number: usize) {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    static LEFT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn begins(
        _: c_uint,
        _: *mut c_void,
        _: *mut c_void,
        _: *mut c_void,
    ) -> c_int {
        if LEFT.fetch_sub(1, Ordering::SeqCst) == 1 {
            // A signal nothing can catch, so that no destructor tidies up.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
        0
    }
    unsafe extern "C" fn opened(
        db: *mut ffi::sqlite3,
        _: *mut *mut c_char,
        _: *const ffi::sqlite3_api_routines,
    ) -> c_int {
        let begun = ffi::SQLITE_TRACE_STMT as c_uint;
        unsafe { ffi::sqlite3_trace_v2(db, begun, Some(begins), std::ptr::null_mut()) }
    }
    LEFT.store(number, Ordering::SeqCst);
    let set = unsafe { ffi::sqlite3_auto_extension(Some(opened)) };
    assert_eq!(set, ffi::SQLITE_OK);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the other tests start it as a process of its own"]
async fn the_process_that_is_killed_as_it_carries_over() {
    let Ok(dir) = std::env::var("CRASH_DIR") else {
        return;
    };
    let word = |name: &str| std::env::var(name).unwrap();
    let slack = Slack::at(
        word("CRASH_API"),
        Duration::from_secs(5),
        Duration::from_millis(20),
    );
    let settings = Settings {
        receivers: vec![akasha()],
        ..Settings::new(
            dir.into(),
            Box::new(Pocket(word("CRASH_KEY"))),
            vec![Arc::new(slack)],
        )
    };
    die_at_statement(word("CRASH_AT").parse().unwrap());
    let started = Gate::start(settings).await;
    // What goes on after a start is no part of carrying over.
    std::process::exit(if started.is_ok() { 0 } else { 1 });
}

/// Everything in the file, table by table.
fn all_of(db: &Connection) -> Vec<(String, Vec<Vec<Cell>>)> {
    let sql = "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name";
    let mut tables = db.prepare(sql).unwrap();
    let names = tables.query_map([], |row| row.get::<_, String>(0)).unwrap();
    names
        .map(|name| {
            let name = name.unwrap();
            let mut all = db.prepare(&format!("SELECT * FROM {name}")).unwrap();
            let width = all.column_count();
            let rows = all
                .query_map([], |row| (0..width).map(|at| row.get(at)).collect())
                .unwrap();
            let rows = rows.collect::<Result<_, _>>().unwrap();
            (name, rows)
        })
        .collect()
}

fn copy_of(dir: &Path, desk: &Desk) -> Desk {
    let copy = Desk {
        key: desk.key.clone(),
        ..Desk::new(desk.connectors.clone())
    };
    let copied = Command::new("cp")
        .arg("-R")
        .arg(dir.join("."))
        .arg(copy.dir.path())
        .status();
    assert!(copied.unwrap().success());
    copy
}

/// A folder with something of everything the person would miss.
async fn old_with_everything() -> Old {
    let old = Old::left().await;
    for (id, state, mark) in [
        (1, "waiting", "nothing"),
        (2, "approved", "nothing"),
        (3, "sending", old.mark.as_str()),
        (4, "sending", "never-posted"),
        (5, "done", "nothing"),
    ] {
        old.request(id, state, mark);
    }
    for (ts, user, person, text) in [
        ("1.2", "URIN", true, "Do not forget this"),
        ("1.3", "UMIKA", false, "Nor what I said"),
    ] {
        old.arrival(
            &format!("studio:D1:{ts}"),
            json!({ "kind": "message", "at": "2026-12-19T09:00:00Z", "ts": ts, "channel": "D1",
                    "thread": ts, "conversation": format!("studio/D1/{ts}"), "user": user,
                    "by": if person { "person" } else { "other" }, "mentions": false,
                    "direct": true, "person": person, "text": text, "material": [] }),
        );
    }
    old.db()
        .execute_batch(
            "INSERT INTO runs VALUES ('r', 'task:12', 0, NULL);
             INSERT INTO pins VALUES ('c1', '#proofs', 'C1');
             INSERT INTO record (at, event, request, entry) VALUES (0, 'connected', NULL, '{}');",
        )
        .unwrap();
    old
}

/// Whether the folder holds the old or the new, whole. It is looked at in a
/// copy, since looking tidies up after a crash.
fn is_carried_over(old: &Old, crashed: &Desk, at: &str) -> bool {
    let copy = copy_of(crashed.dir.path(), crashed);
    let db = Connection::open(Old::path(&copy)).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let left = all_of(&db);
    let before = all_of(&old.db());
    if version == 5 {
        assert!(left == before, "{at}: something old changed");
        return false;
    }
    let rows = |all: &[(String, Vec<Vec<Cell>>)], table: &str| {
        let found = all.iter().find(|(name, _)| name == table);
        found.map(|(_, rows)| rows.clone())
    };
    // The same call under its key has to stay the same call.
    let keys = rows(&left, "keys");
    assert!(keys == rows(&before, "keys"), "{at}: a key is gone");
    let count = |table: &str| rows(&left, table).map(|rows| rows.len());
    assert_eq!(
        (count("accounts"), count("calls"), count("requests")),
        (Some(1), Some(5), None),
        "{at}"
    );
    true
}

/// Starts Gate on what a crash left, and checks that all of it is there once.
async fn goes_on(old: &Old, crashed: &Desk, at: &str) {
    let gate = Gate::start(crashed.settings())
        .await
        .unwrap_or_else(|error| panic!("{at}: it does not start again: {error}"));
    let account = gate.accounts().remove(0);
    assert_eq!(account.id.as_str(), old.connection, "{at}");
    assert_eq!(account.trouble, None, "{at}");
    listens(&gate).await;
    for (id, state) in [
        (1, "failed"),
        (2, "failed"),
        (3, "done"),
        (4, "unknown"),
        (5, "done"),
    ] {
        until_state(&gate, &json!({ "id": id.to_string() }), state).await;
    }
    let events = eventually("everything arrived", async || {
        let mut all = arrivals(&gate).await;
        all.retain(|one| one["kind"] != "gap");
        (all.len() >= 6).then_some(all)
    });
    let mut events: Vec<_> = events
        .await
        .into_iter()
        .map(|one| {
            let body = &one["body"];
            let what = body["text"].as_str().or(body["state"].as_str()).unwrap();
            let call = body["call"].as_str().unwrap_or_default();
            format!("{} {call} {what}", one["kind"].as_str().unwrap())
        })
        .collect();
    events.sort();
    assert_eq!(
        events,
        [
            "message  Do not forget this",
            "message  Nor what I said",
            "outcome 1 failed",
            "outcome 2 failed",
            "outcome 3 done",
            "outcome 4 unknown",
        ],
        "{at}"
    );
    let (ledger, _) = gate.ledger(LedgerFilter::default()).unwrap();
    let times = |event: &str| ledger.iter().filter(|one| one.event == event).count();
    assert_eq!((times("connected"), times("run_closed")), (1, 1), "{at}");
    let names = std::fs::read_to_string(crashed.dir.path().join("rules-names.json")).unwrap();
    let names: Value = serde_json::from_str(&names).unwrap();
    assert_eq!(names[0]["id"], "C1", "{at}");
    assert_eq!(old.workspace.texts(DIRECT), ["The proofs are dry."], "{at}");
    gate.stop().await;
}

fn width() -> usize {
    std::thread::available_parallelism().map_or(2, |cores| cores.get().clamp(2, 12))
}

/// Does it beside everything else, on a thread of its own.
fn apart<T: Send + 'static>(
    work: impl AsyncFnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || runtime.block_on(work()))
}

/// Carries a copy over until the statement of this number. Nothing where it
/// was over before that.
async fn killed_at(old: &Old, number: usize) -> Option<Desk> {
    let copy = copy_of(old.desk.dir.path(), &old.desk);
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "the_process_that_is_killed_as_it_carries_over",
            "--ignored",
        ])
        .env("CRASH_DIR", copy.dir.path())
        .env("CRASH_KEY", &copy.key)
        .env("CRASH_API", old.workspace.api())
        .env("CRASH_AT", number.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let ended = apart(async move || child.status().unwrap()).await.unwrap();
    match ended.code() {
        None => Some(copy),
        Some(code) => {
            assert_eq!(code, 0, "statement {number}: the start failed");
            None
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_between_any_two_statements_gate_has_the_old_or_the_new_and_goes_on() {
    let old = Arc::new(old_with_everything().await);
    let (mut first, mut carried) = (1, Vec::new());
    loop {
        let tried: Vec<_> = (first..first + width())
            .map(|number| {
                let old = Arc::clone(&old);
                apart(async move || {
                    let crashed = killed_at(&old, number).await?;
                    let at = format!("statement {number}");
                    let is_new = is_carried_over(&old, &crashed, &at);
                    goes_on(&old, &crashed, &at).await;
                    Some(is_new)
                })
            })
            .collect();
        first += tried.len();
        let mut over = false;
        for one in tried {
            match one.await.unwrap() {
                Some(is_new) => carried.push(is_new),
                None => over = true,
            }
        }
        if over {
            break;
        }
    }
    println!("killed at {} statements", carried.len());
    // It was killed before the change as well as after it, and nothing turned
    // back.
    assert!(carried.contains(&false) && carried.contains(&true));
    assert!(carried.is_sorted());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_reached_the_disk_in_part_is_no_change() {
    // As SQLite lays its log out: a header, and for each page one of its own.
    const HEADER: u64 = 32;
    const FRAME: u64 = 24 + 4096;
    let old = Arc::new(old_with_everything().await);
    let mut number = 1;
    let crashed = loop {
        let crashed = killed_at(&old, number).await.unwrap();
        if is_carried_over(&old, &crashed, "the whole") {
            break Arc::new(crashed);
        }
        number += 1;
    };
    let log = |desk: &Desk| desk.dir.path().join("data/gate.sqlite3-wal");
    let whole = std::fs::metadata(log(&crashed)).unwrap().len();
    let frames = (whole - HEADER) / FRAME;
    assert_eq!(HEADER + frames * FRAME, whole);
    let ends = (0..=frames).map(|frame| HEADER + frame * FRAME);
    let cuts: Vec<_> = ends.flat_map(|end| [end - HEADER / 2, end]).collect();
    println!("cut at {} places", cuts.len());
    let mut carried = Vec::new();
    for some in cuts.chunks(width()) {
        let tried: Vec<_> = some
            .iter()
            .map(|&cut| {
                let (old, crashed) = (Arc::clone(&old), Arc::clone(&crashed));
                apart(async move || {
                    let copy = copy_of(crashed.dir.path(), &crashed);
                    let file = std::fs::File::options().write(true).open(log(&copy));
                    file.unwrap().set_len(cut).unwrap();
                    // It is only in memory until the computer stops.
                    let index = copy.dir.path().join("data/gate.sqlite3-shm");
                    std::fs::remove_file(index).unwrap();
                    let at = format!("log cut at {cut}");
                    let is_new = is_carried_over(&old, &copy, &at);
                    goes_on(&old, &copy, &at).await;
                    is_new
                })
            })
            .collect();
        for one in tried {
            carried.push(one.await.unwrap());
        }
    }
    // Only the last page makes it a change.
    let (last, others) = carried.split_last().unwrap();
    assert!(*last && !others.contains(&true));
}
