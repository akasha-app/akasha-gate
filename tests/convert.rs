//! What a Gate that still judged for itself kept is carried over once.

mod support;

use akasha_gate_connector::error::GateError;
use akasha_gate_core::{Gate, LedgerFilter};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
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
async fn what_may_have_been_done_before_is_not_done_again_under_another_key() {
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
    let run = run_for_task(&gate, "12");
    let again = act(&gate, &run, say("another", "The proofs are dry.")).await;
    assert_eq!(
        (&again["id"], &again["state"]),
        (&json!("1"), &json!("unknown"))
    );
    assert_eq!(old.workspace.texts(DIRECT), ["The proofs are dry."]);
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
async fn a_gate_that_let_in_only_runs_is_carried_over_and_can_let_an_ai_in() {
    let (workspace, desk, gate) = office().await;
    act(&gate, &run_for_task(&gate, "1"), say("a", "Dry.")).await;
    let account = gate.accounts().remove(0).id;
    gate.stop().await;
    drop(gate);
    let db = Connection::open(Old::path(&desk)).unwrap();
    db.execute_batch("DROP TABLE ais; PRAGMA user_version = 6;")
        .unwrap();
    let gate = desk.gate().await;
    let version = "PRAGMA user_version";
    let version: i64 = db.query_row(version, [], |row| row.get(0)).unwrap();
    assert_eq!(version, 7);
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
