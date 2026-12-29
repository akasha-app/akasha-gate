//! What Gate keeps: accounts, entrances, requests, arrivals and the record.

use crate::request::{Content, Request, State};
use akasha_gate_connector::error::{GateError, Result};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const FORMAT: i64 = 5;

/// Called after each commit. Tests stop the process there, to see that Gate
/// can be stopped between any two steps.
pub type Watch = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Store {
    db: Mutex<Connection>,
    watch: Option<Watch>,
}

/// What one transaction can read and write.
pub(crate) struct Session<'a> {
    tx: Transaction<'a>,
}

/// An account as Gate keeps it. Its keys are in the vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Account {
    pub name: String,
    pub kind: String,
    /// New with every connecting, so that an approval for one account never
    /// counts for another that took its name.
    pub connection: String,
    pub identity: String,
    pub profile: Value,
    pub shows: Value,
    pub connected: Timestamp,
    /// Up to where the direct conversation was taken.
    pub caught_up: Option<String>,
    /// When Gate last knew that it was listening.
    pub heard: Option<Timestamp>,
}

#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub id: String,
    pub subject: String,
    pub opened: Timestamp,
    pub closed: Option<Timestamp>,
}

#[derive(Debug, Clone)]
pub(crate) struct Queued {
    pub id: String,
    pub at: Timestamp,
    pub account: Option<String>,
    /// Where it came from, when the rules decide whether it is handed over.
    pub target: Option<String>,
    pub body: Value,
}

/// Something said in a conversation: by the person, or by others, whose
/// words are only ever shown as quoted material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Words {
    /// The message it was said in.
    pub source: String,
    /// Where it was said, unless no rule can keep it from the secretary.
    pub target: Option<String>,
    pub at: Timestamp,
    pub text: String,
    /// Whether it named the secretary, or was said where only it reads.
    pub named: bool,
    pub by: By,
    /// The member who wrote it, unless it was the person.
    pub user: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Person,
    /// Another member typed it.
    Other,
    /// A program, or Slack itself, may have written it.
    Program,
    /// The secretary posted it through Gate.
    Secretary,
}

impl By {
    pub fn name(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Other => "other",
            Self::Program => "program",
            Self::Secretary => "secretary",
        }
    }

    fn parse(name: &str) -> Self {
        match name {
            "person" => Self::Person,
            "other" => Self::Other,
            "secretary" => Self::Secretary,
            _ => Self::Program,
        }
    }
}

/// A message of Gate's own to the person.
#[derive(Debug, Clone)]
pub(crate) struct Notice {
    pub n: i64,
    pub text: String,
    pub thread: Option<String>,
    pub mark: String,
    pub tried: bool,
}

impl Store {
    pub fn open(dir: &Path, watch: Option<Watch>) -> Result<Self> {
        let mut db = Connection::open(dir.join("gate.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(20))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // What was recorded must outlive a power failure: the action that
        // follows it does.
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "fullfsync", true)?;
        db.pragma_update(None, "secure_delete", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut version = tx.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?;
        for (from, upgrade) in [(0, SCHEMA), (2, WITHOUT_SIGNS), (3, WHOSE_WORDS), (4, LEFT)] {
            if version == from {
                tx.execute_batch(upgrade)?;
                version = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            }
        }
        if version != FORMAT {
            return Err(GateError::UnsupportedData);
        }
        tx.commit()?;
        Ok(Self {
            db: Mutex::new(db),
            watch,
        })
    }

    pub fn read<T>(&self, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        work(&Session {
            tx: db.transaction()?,
        })
    }

    /// Takes what was removed out of the log beside the database as well.
    pub fn flush(&self) -> Result<()> {
        let db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Runs `work` alone and keeps what it wrote only if it succeeds.
    pub fn write<T>(&self, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        let session = Session {
            tx: db.transaction_with_behavior(TransactionBehavior::Immediate)?,
        };
        let result = work(&session)?;
        session.tx.commit()?;
        if let Some(watch) = &self.watch {
            watch();
        }
        Ok(result)
    }
}

const SCHEMA: &str = "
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
    kept INTEGER NOT NULL, text TEXT NOT NULL, PRIMARY KEY (subject, source));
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
PRAGMA user_version = 3;";

/// Format 2 kept which messages had a reaction.
const WITHOUT_SIGNS: &str = "
DROP TABLE signs;
DROP TABLE latest;
PRAGMA user_version = 3;";

/// Format 3 kept only what the person said, and only what named the
/// secretary.
const WHOSE_WORDS: &str = "
ALTER TABLE words ADD COLUMN named INTEGER NOT NULL DEFAULT 1;
ALTER TABLE words ADD COLUMN whose TEXT NOT NULL DEFAULT 'person';
ALTER TABLE words ADD COLUMN user TEXT;
ALTER TABLE words ADD COLUMN name TEXT;
PRAGMA user_version = 4;";

/// Format 4 did not know how Gate left what it changed.
const LEFT: &str = "
CREATE TABLE left_as (
    connection TEXT NOT NULL, item TEXT NOT NULL, at INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY (connection, item));
PRAGMA user_version = 5;";

fn decode<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| GateError::Storage("unreadable entry".into()))
}

fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| GateError::Storage("unwritable entry".into()))
}

fn time(at: i64) -> Timestamp {
    Timestamp::from_millisecond(at).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Whether Gate still has something to do for the request.
fn open(request: &Request) -> bool {
    matches!(
        request.state,
        State::Judging | State::Waiting | State::Approved | State::Sending
    ) || request.state == State::Unknown && !request.looked
}

impl Session<'_> {
    pub fn settled(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row("SELECT value FROM settled WHERE name = ?1", [name], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn settle(&self, name: &str, value: &str) -> Result<()> {
        self.tx.execute(
            "INSERT INTO settled (name, value) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET value = excluded.value",
            [name, value],
        )?;
        Ok(())
    }

    pub fn record(
        &self,
        at: Timestamp,
        event: &str,
        request: Option<i64>,
        entry: &Value,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO record (at, event, request, entry) VALUES (?1, ?2, ?3, ?4)",
            params![at.as_millisecond(), event, request, encode(entry)?],
        )?;
        Ok(())
    }

    /// The latest entries, oldest first, and whether there are older ones.
    pub fn entries(
        &self,
        request: Option<i64>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<Value>, bool)> {
        let mut statement = self.tx.prepare(
            "SELECT n, at, event, request, entry FROM record
             WHERE (?1 IS NULL OR request = ?1) AND (?2 IS NULL OR n < ?2)
             ORDER BY n DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![request, before, most(limit)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (n, at, event, request, entry) = row?;
            let mut body = json!({ "n": n, "at": time(at), "event": event });
            if let Some(request) = request {
                body["request"] = request.into();
            }
            if let Value::Object(entry) = decode(&entry)? {
                for (name, value) in entry {
                    body[name] = value;
                }
            }
            entries.push(body);
        }
        let more = entries.len() > limit;
        entries.truncate(limit);
        entries.reverse();
        Ok((entries, more))
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut statement = self.tx.prepare("SELECT body FROM accounts ORDER BY name")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| decode(&row?)).collect()
    }

    pub fn account(&self, name: &str) -> Result<Account> {
        let body: Option<String> = self
            .tx
            .query_row("SELECT body FROM accounts WHERE name = ?1", [name], |row| {
                row.get(0)
            })
            .optional()?;
        decode(&body.ok_or(GateError::UnknownAccount)?)
    }

    pub fn save_account(&self, account: &Account) -> Result<()> {
        self.tx.execute(
            "INSERT INTO accounts (name, body) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET body = excluded.body",
            params![account.name, encode(account)?],
        )?;
        Ok(())
    }

    pub fn remove_account(&self, account: &Account) -> Result<()> {
        self.tx
            .execute("DELETE FROM accounts WHERE name = ?1", [&account.name])?;
        self.tx.execute(
            "DELETE FROM pins WHERE connection = ?1",
            [&account.connection],
        )?;
        self.tx.execute(
            "DELETE FROM left_as WHERE connection = ?1",
            [&account.connection],
        )?;
        Ok(())
    }

    pub fn pin(&self, connection: &str, name: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row(
                "SELECT target FROM pins WHERE connection = ?1 AND name = ?2",
                [connection, name],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_pin(&self, connection: &str, name: &str, target: &str) -> Result<()> {
        self.tx.execute(
            "INSERT OR REPLACE INTO pins (connection, name, target) VALUES (?1, ?2, ?3)",
            [connection, name, target],
        )?;
        Ok(())
    }

    /// Forgets the names no rule uses any more.
    pub fn keep_pins(&self, kept: &[(String, String)]) -> Result<()> {
        let mut statement = self.tx.prepare("SELECT connection, name FROM pins")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows.collect::<Result<Vec<_>, _>>()? {
            if !kept.contains(&row) {
                self.tx.execute(
                    "DELETE FROM pins WHERE connection = ?1 AND name = ?2",
                    [row.0, row.1],
                )?;
            }
        }
        Ok(())
    }

    pub fn open_run(&self, run: &Run) -> Result<()> {
        self.tx.execute(
            "INSERT INTO runs (id, subject, opened) VALUES (?1, ?2, ?3)",
            params![run.id, run.subject, run.opened.as_millisecond()],
        )?;
        Ok(())
    }

    pub fn close_run(&self, id: &str, at: Timestamp) -> Result<bool> {
        Ok(self.tx.execute(
            "UPDATE runs SET closed = ?2 WHERE id = ?1 AND closed IS NULL",
            params![id, at.as_millisecond()],
        )? > 0)
    }

    pub fn run(&self, id: &str) -> Result<Run> {
        self.runs("id = ?1", [id])?
            .pop()
            .ok_or(GateError::UnknownRun)
    }

    pub fn open_runs(&self) -> Result<Vec<Run>> {
        self.runs("closed IS NULL", [])
    }

    fn runs(&self, which: &str, values: impl rusqlite::Params) -> Result<Vec<Run>> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT id, subject, opened, closed FROM runs WHERE {which} ORDER BY opened, id"
        ))?;
        let rows = statement.query_map(values, |row| {
            Ok(Run {
                id: row.get(0)?,
                subject: row.get(1)?,
                opened: time(row.get(2)?),
                closed: row.get::<_, Option<i64>>(3)?.map(time),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_request(&self, request: &mut Request, content: Option<&Content>) -> Result<()> {
        self.tx.execute(
            "INSERT INTO requests (subject, state, digest, connection, target, open, body)
             VALUES (?1, '', ?2, ?3, ?4, 1, '')",
            params![
                request.subject,
                request.digest,
                request.connection,
                request.target.id
            ],
        )?;
        request.id = self.tx.last_insert_rowid();
        if let Some(content) = content {
            self.tx.execute(
                "INSERT INTO contents (request, created, body) VALUES (?1, ?2, ?3)",
                params![
                    request.id,
                    request.created.as_millisecond(),
                    encode(content)?
                ],
            )?;
        }
        self.save_request(request)
    }

    pub fn save_request(&self, request: &Request) -> Result<()> {
        self.tx.execute(
            "UPDATE requests SET state = ?2, reference = ?3, sent_at = ?4, open = ?5, body = ?6,
             digest = ?7
             WHERE id = ?1",
            params![
                request.id,
                request.state.name(),
                request.outcome.as_ref().map(|outcome| &outcome.id),
                request.sent_at.map(Timestamp::as_millisecond),
                open(request),
                encode(request)?,
                request.digest
            ],
        )?;
        Ok(())
    }

    pub fn request(&self, id: i64) -> Result<Request> {
        self.requests("id = ?1", [id], 1)?
            .0
            .pop()
            .ok_or(GateError::UnknownRequest)
    }

    /// The requests Gate still has something to do for, oldest first.
    pub fn open_requests(&self) -> Result<Vec<Request>> {
        let mut found = self.requests("open", [], usize::MAX)?.0;
        found.reverse();
        Ok(found)
    }

    /// How many requests nobody has decided on, of one piece of work or of all.
    pub fn undecided(&self, subject: Option<&str>) -> Result<usize> {
        let count: i64 = self.tx.query_row(
            "SELECT count(*) FROM requests WHERE open AND state IN ('judging', 'waiting')
             AND (?1 IS NULL OR subject = ?1)",
            [subject],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    /// The latest requests, newest first, and whether there are more.
    pub fn list_requests(
        &self,
        subject: Option<&str>,
        state: Option<State>,
        limit: usize,
    ) -> Result<(Vec<Request>, bool)> {
        self.requests(
            "(?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR state = ?2)",
            params![subject, state.map(State::name)],
            limit,
        )
    }

    /// The latest request for the same resolved action and the same work that
    /// was or may yet be carried out.
    pub fn same_request(&self, subject: &str, digest: &str) -> Result<Option<Request>> {
        let which = "subject = ?1 AND digest = ?2
             AND state NOT IN ('refused', 'expired', 'withdrawn', 'failed')";
        Ok(self.requests(which, [subject, digest], 1)?.0.pop())
    }

    /// The request in which the person refused the same, unless they took
    /// that back.
    pub fn refusal(&self, subject: &str, digest: &str) -> Result<Option<Request>> {
        let which = "subject = ?1 AND digest = ?2 AND state = 'refused'
             AND json_extract(body, '$.decided.by') = 'person'
             AND NOT json_extract(body, '$.lifted')";
        Ok(self.requests(which, [subject, digest], 1)?.0.pop())
    }

    fn requests(
        &self,
        which: &str,
        values: impl rusqlite::Params,
        limit: usize,
    ) -> Result<(Vec<Request>, bool)> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT id, body FROM requests WHERE {which} ORDER BY id DESC LIMIT {}",
            most(limit)
        ))?;
        let rows = statement.query_map(values, |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (id, body) = row?;
            let mut request: Request = decode(&body)?;
            request.id = id;
            found.push(request);
        }
        let more = found.len() > limit;
        found.truncate(limit);
        Ok((found, more))
    }

    /// How many actions a rule let through for these targets since then.
    pub fn allowed_since(
        &self,
        connection: &str,
        action: &str,
        targets: &[String],
        since: Timestamp,
    ) -> Result<usize> {
        let mut statement = self.tx.prepare(
            "SELECT target, body FROM requests WHERE connection = ?1 AND sent_at > ?2
             AND state <> 'failed'",
        )?;
        let rows = statement.query_map(params![connection, since.as_millisecond()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut count = 0;
        for row in rows {
            let (target, body) = row?;
            let request: Request = decode(&body)?;
            if request.action == action
                && targets.contains(&target)
                && matches!(request.decided, Some(crate::request::Decision::Rule { .. }))
            {
                count += 1;
            }
        }
        Ok(count)
    }

    /// References that belong to other requests.
    pub fn taken(&self, not: i64) -> Result<Vec<String>> {
        let mut statement = self.tx.prepare(
            "SELECT reference FROM requests
             WHERE id <> ?1 AND reference IS NOT NULL",
        )?;
        let rows = statement.query_map([not], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The request whose action the service knows under this reference.
    pub fn request_of(&self, connection: &str, reference: &str) -> Result<Option<i64>> {
        Ok(self
            .tx
            .query_row(
                "SELECT id FROM requests WHERE connection = ?1 AND reference = ?2",
                [connection, reference],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn content(&self, request: i64) -> Result<Option<Content>> {
        self.tx
            .query_row(
                "SELECT body FROM contents WHERE request = ?1",
                [request],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|body| decode(&body))
            .transpose()
    }

    /// Exchanges what a request carries.
    pub fn set_content(&self, request: i64, content: &Content) -> Result<()> {
        self.tx.execute(
            "UPDATE contents SET body = ?2 WHERE request = ?1",
            params![request, encode(content)?],
        )?;
        Ok(())
    }

    pub fn remove_content(&self, request: i64) -> Result<()> {
        self.tx
            .execute("DELETE FROM contents WHERE request = ?1", [request])?;
        Ok(())
    }

    /// Removes what was written before then, for requests that are settled.
    pub fn remove_contents(&self, before: Timestamp) -> Result<usize> {
        Ok(self.tx.execute(
            "DELETE FROM contents WHERE created < ?1
             AND request NOT IN (SELECT id FROM requests WHERE open)",
            [before.as_millisecond()],
        )?)
    }

    /// The request this key stands for, with the digest it was used for.
    pub fn key(&self, subject: &str, key: &str) -> Result<Option<(String, i64)>> {
        Ok(self
            .tx
            .query_row(
                "SELECT digest, request FROM keys WHERE subject = ?1 AND key = ?2",
                [subject, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn set_key(&self, subject: &str, key: &str, digest: &str, request: i64) -> Result<()> {
        self.tx.execute(
            "INSERT INTO keys (subject, key, digest, request) VALUES (?1, ?2, ?3, ?4)",
            params![subject, key, digest, request],
        )?;
        Ok(())
    }

    /// Notes that the thing arrived. False when it had arrived before.
    pub fn see(
        &self,
        id: &str,
        at: Timestamp,
        account: &str,
        position: Option<&str>,
    ) -> Result<bool> {
        Ok(self.tx.execute(
            "INSERT OR IGNORE INTO seen (id, at, account, position) VALUES (?1, ?2, ?3, ?4)",
            params![id, at.as_millisecond(), account, position],
        )? > 0)
    }

    /// Forgets old identities, except where catching up could still meet them.
    pub fn forget_seen(&self, before: Timestamp) -> Result<()> {
        for account in self.accounts()? {
            self.tx.execute(
                "DELETE FROM seen WHERE at < ?1 AND account = ?2
                 AND (position IS NULL OR position < ?3)",
                params![
                    before.as_millisecond(),
                    account.name,
                    account.caught_up.unwrap_or_default()
                ],
            )?;
        }
        Ok(())
    }

    pub fn left(&self, connection: &str, item: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row(
                "SELECT body FROM left_as WHERE connection = ?1 AND item = ?2",
                [connection, item],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn leave(&self, connection: &str, item: &str, body: &str, at: Timestamp) -> Result<()> {
        self.tx.execute(
            "INSERT INTO left_as (connection, item, at, body) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (connection, item) DO UPDATE SET at = excluded.at, body = excluded.body",
            params![connection, item, at.as_millisecond(), body],
        )?;
        Ok(())
    }

    pub fn drop_left(&self, connection: &str, item: &str, body: &str) -> Result<()> {
        self.tx.execute(
            "DELETE FROM left_as WHERE connection = ?1 AND item = ?2 AND body = ?3",
            [connection, item, body],
        )?;
        Ok(())
    }

    pub fn forget_left(&self, before: Timestamp) -> Result<()> {
        self.tx.execute(
            "DELETE FROM left_as WHERE at < ?1",
            [before.as_millisecond()],
        )?;
        Ok(())
    }

    pub fn queue(&self, arrival: &Queued, droppable: bool) -> Result<()> {
        self.tx.execute(
            "INSERT INTO arrivals (id, at, account, target, body, droppable)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                arrival.id,
                arrival.at.as_millisecond(),
                arrival.account,
                arrival.target,
                encode(&arrival.body)?,
                droppable
            ],
        )?;
        Ok(())
    }

    /// The oldest arrivals nobody confirmed, and whether there are more.
    /// `all` is false to leave out those the rules decide about.
    pub fn arrivals(&self, all: bool, limit: usize) -> Result<(Vec<Queued>, bool)> {
        let mut statement = self.tx.prepare(
            "SELECT id, at, account, target, body FROM arrivals
             WHERE ?1 OR target IS NULL ORDER BY n LIMIT ?2",
        )?;
        let rows = statement.query_map(params![all, most(limit)], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (id, at, account, target, body) = row?;
            found.push(Queued {
                id,
                at: time(at),
                account,
                target,
                body: decode(&body)?,
            });
        }
        let more = found.len() > limit;
        found.truncate(limit);
        Ok((found, more))
    }

    pub fn set_arrival(&self, id: &str, body: &Value) -> Result<()> {
        self.tx.execute(
            "UPDATE arrivals SET body = ?2 WHERE id = ?1",
            params![id, encode(body)?],
        )?;
        Ok(())
    }

    /// Takes a confirmed arrival out. False when it was not there.
    pub fn confirm(&self, id: &str) -> Result<bool> {
        Ok(self
            .tx
            .execute("DELETE FROM arrivals WHERE id = ?1", [id])?
            > 0)
    }

    /// Drops the oldest droppable arrivals beyond `most`, those of the accounts
    /// in `spared` aside. Returns, for each account, from when to when they came.
    pub fn drop_arrivals(
        &self,
        most: usize,
        spared: &[&str],
    ) -> Result<Vec<(String, Timestamp, Timestamp)>> {
        let may = "droppable AND ifnull(account, '') NOT IN (SELECT value FROM json_each(?2))";
        let beyond = format!(
            "{may} AND n NOT IN (SELECT n FROM arrivals WHERE {may} ORDER BY n DESC LIMIT ?1)"
        );
        let spared = json!(spared).to_string();
        let most = i64::try_from(most).unwrap_or(i64::MAX);
        let mut statement = self.tx.prepare(&format!(
            "SELECT account, min(at), max(at) FROM arrivals
             WHERE {beyond} AND account IS NOT NULL GROUP BY account"
        ))?;
        let rows = statement.query_map(params![most, spared], |row| {
            Ok((row.get(0)?, time(row.get(1)?), time(row.get(2)?)))
        })?;
        let dropped = rows.collect::<Result<Vec<_>, _>>()?;
        self.tx.execute(
            &format!("DELETE FROM arrivals WHERE {beyond}"),
            params![most, spared],
        )?;
        Ok(dropped)
    }

    /// Drops everything that arrived over an account and nobody confirmed.
    pub fn drop_arrivals_of(&self, account: &str) -> Result<()> {
        self.tx
            .execute("DELETE FROM arrivals WHERE account = ?1", [account])?;
        Ok(())
    }

    /// Takes out the account's gap of dropped arrivals and returns its start.
    pub fn take_gap(&self, account: &str) -> Result<Option<Timestamp>> {
        let body: Option<String> = self
            .tx
            .query_row(
                "DELETE FROM arrivals WHERE account = ?1
                 AND NOT droppable AND json_extract(body, '$.why') = 'dropped'
                 AND json_extract(body, '$.kind') = 'gap' RETURNING body",
                [account],
                |row| row.get(0),
            )
            .optional()?;
        let Some(body) = body else { return Ok(None) };
        let body: Value = decode(&body)?;
        Ok(body["from"].as_str().and_then(|from| from.parse().ok()))
    }

    /// Keeps something said for a conversation, a run, a task or a request,
    /// which `subject` names. Of what others said, only the latest stays.
    pub fn add_words(&self, subject: &str, words: &Words, now: Timestamp) -> Result<()> {
        self.tx.execute(
            "INSERT OR REPLACE INTO words
             (subject, source, target, at, kept, text, named, whose, user, name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                subject,
                words.source,
                words.target,
                words.at.as_millisecond(),
                now.as_millisecond(),
                words.text,
                words.named,
                words.by.name(),
                words.user,
                words.name,
            ],
        )?;
        if words.by != By::Person {
            self.tx.execute(
                "DELETE FROM words WHERE subject = ?1 AND whose != 'person' AND source NOT IN
                 (SELECT source FROM words WHERE subject = ?1 AND whose != 'person'
                  ORDER BY at DESC, source DESC LIMIT ?2)",
                params![subject, MOST_WORDS],
            )?;
        }
        Ok(())
    }

    /// What the person said for this subject, oldest first. Of very much, the
    /// latest.
    pub fn words(&self, subject: &str) -> Result<Vec<Words>> {
        self.said(subject, "whose = 'person'")
    }

    /// What others said for this subject, the secretary included, oldest
    /// first. Of very much, the latest.
    pub fn others(&self, subject: &str) -> Result<Vec<Words>> {
        self.said(subject, "whose != 'person'")
    }

    fn said(&self, subject: &str, whose: &str) -> Result<Vec<Words>> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT {WORDS} FROM words WHERE subject = ?1 AND {whose}
             ORDER BY at DESC, source DESC LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![subject, MOST_WORDS], words_of)?;
        let mut found = Vec::new();
        let mut length = 0;
        for words in rows {
            let words = words?;
            length += words.text.chars().count();
            // The latest always stays whole: half an instruction can say
            // something else.
            if length > LONGEST_WORDS && !found.is_empty() {
                break;
            }
            found.push(words);
        }
        found.reverse();
        Ok(found)
    }

    /// Every message whose words are kept, whoever said them.
    pub fn all_words(&self) -> Result<Vec<Words>> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT {WORDS} FROM words GROUP BY source ORDER BY at, source"
        ))?;
        let rows = statement.query_map([], words_of)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Lets `to` rest on what the person said for `from`. Returns how much.
    pub fn copy_words(&self, from: &str, to: &str, now: Timestamp) -> Result<usize> {
        let words = self.words(from)?;
        for one in &words {
            self.add_words(to, one, now)?;
        }
        Ok(words.len())
    }

    /// Lets `to` see what everybody said for `from`.
    pub fn copy_said(&self, from: &str, to: &str, now: Timestamp) -> Result<()> {
        self.copy_words(from, to, now)?;
        for one in self.others(from)? {
            self.add_words(to, &one, now)?;
        }
        Ok(())
    }

    /// Whoever said a message wrote it anew; `person` tells whether that was
    /// the person. Returns every subject whose words changed.
    pub fn change_words(
        &self,
        source: &str,
        text: &str,
        named: bool,
        person: bool,
    ) -> Result<Vec<String>> {
        // Words kept as one speaker's never become another's.
        let other = match person {
            true => "whose != 'person'",
            false => "whose = 'person'",
        };
        let mut statement = self.tx.prepare(&format!(
            "SELECT subject FROM words WHERE source = ?1
             AND ({other} OR text IS NOT ?2 OR named IS NOT ?3)"
        ))?;
        let rows = statement.query_map(params![source, text, named], |row| row.get(0))?;
        let subjects = rows.collect::<Result<_, _>>()?;
        self.tx.execute(
            &format!("DELETE FROM words WHERE source = ?1 AND {other}"),
            [source],
        )?;
        self.tx.execute(
            "UPDATE words SET text = ?2, named = ?3 WHERE source = ?1",
            params![source, text, named],
        )?;
        Ok(subjects)
    }

    /// A message is gone. Returns every subject that rested on it.
    pub fn drop_words(&self, source: &str) -> Result<Vec<String>> {
        let mut statement = self
            .tx
            .prepare("SELECT subject FROM words WHERE source = ?1")?;
        let rows = statement.query_map([source], |row| row.get(0))?;
        let subjects = rows.collect::<Result<_, _>>()?;
        self.tx
            .execute("DELETE FROM words WHERE source = ?1", [source])?;
        Ok(subjects)
    }

    pub fn remove_words(&self, subject: &str) -> Result<()> {
        self.tx
            .execute("DELETE FROM words WHERE subject = ?1", [subject])?;
        Ok(())
    }

    pub fn forget_words(&self, before: Timestamp) -> Result<()> {
        self.tx.execute(
            "DELETE FROM words WHERE kept < ?1",
            [before.as_millisecond()],
        )?;
        Ok(())
    }

    /// Queues a message to the person. False when the key was used before.
    pub fn notify(
        &self,
        key: Option<&str>,
        text: &str,
        thread: Option<&str>,
        mark: &str,
    ) -> Result<bool> {
        Ok(self.tx.execute(
            "INSERT OR IGNORE INTO notices (key, text, thread, mark, tried)
             VALUES (?1, ?2, ?3, ?4, 0)",
            params![key, text, thread, mark],
        )? > 0)
    }

    /// The first unsent message after the one numbered.
    pub fn next_notice(&self, after: i64) -> Result<Option<Notice>> {
        Ok(self
            .tx
            .query_row(
                "SELECT n, text, thread, mark, tried FROM notices
                 WHERE sent IS NULL AND n > ?1 ORDER BY n LIMIT 1",
                [after],
                |row| {
                    Ok(Notice {
                        n: row.get(0)?,
                        text: row.get(1)?,
                        thread: row.get(2)?,
                        mark: row.get(3)?,
                        tried: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn tried_notice(&self, n: i64) -> Result<()> {
        self.tx
            .execute("UPDATE notices SET tried = 1 WHERE n = ?1", [n])?;
        Ok(())
    }

    pub fn sent_notice(&self, n: i64, at: &str) -> Result<()> {
        self.tx
            .execute("UPDATE notices SET sent = ?2 WHERE n = ?1", params![n, at])?;
        Ok(())
    }

    /// The text of the notice used under this key.
    pub fn noticed(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .tx
            .query_row("SELECT text FROM notices WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }
}

const WORDS: &str = "source, target, at, text, named, whose, user, name";

fn words_of(row: &rusqlite::Row) -> rusqlite::Result<Words> {
    Ok(Words {
        source: row.get(0)?,
        target: row.get(1)?,
        at: time(row.get(2)?),
        text: row.get(3)?,
        named: row.get(4)?,
        by: By::parse(&row.get::<_, String>(5)?),
        user: row.get(6)?,
        name: row.get(7)?,
    })
}

/// How much of what the person said is taken along: enough to understand an
/// instruction, and little enough for a model to read with every request.
const MOST_WORDS: i64 = 20;
const LONGEST_WORDS: usize = 20_000;

fn most(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1)
}

/// How long the identities of confirmed arrivals are kept.
pub(crate) const SEEN_KEPT: SignedDuration = SignedDuration::from_hours(90 * 24);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_version_before_wrote_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let before = Connection::open(dir.path().join("gate.sqlite3")).unwrap();
        before.execute_batch(SCHEMA).unwrap();
        before
            .execute_batch(
                "CREATE TABLE latest (conversation TEXT);
                 CREATE TABLE signs (conversation TEXT);
                 INSERT INTO settled VALUES ('tally', 'kept');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        drop(before);
        for _ in 0..2 {
            let store = Store::open(dir.path(), None).unwrap();
            let kept = store.read(|session| session.settled("tally")).unwrap();
            assert_eq!(kept.as_deref(), Some("kept"));
        }
    }

    #[test]
    fn the_words_kept_before_named_the_secretary_and_were_the_persons() {
        let dir = tempfile::tempdir().unwrap();
        let before = Connection::open(dir.path().join("gate.sqlite3")).unwrap();
        before.execute_batch(SCHEMA).unwrap();
        before
            .execute(
                "INSERT INTO words VALUES ('conversation:s/C1/1.5', 's:C1:1.5', 'C1', 1, 1, 'Go')",
                [],
            )
            .unwrap();
        drop(before);
        let store = Store::open(dir.path(), None).unwrap();
        let subject = "conversation:s/C1/1.5";
        let (words, others) = store
            .read(|session| Ok((session.words(subject)?, session.others(subject)?)))
            .unwrap();
        assert_eq!(
            words
                .iter()
                .map(|one| (one.text.as_str(), one.named, &one.by))
                .collect::<Vec<_>>(),
            [("Go", true, &By::Person)]
        );
        assert!(others.is_empty());
    }

    #[test]
    fn the_record_can_be_added_to_but_neither_changed_nor_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), None).unwrap();
        let at = Timestamp::UNIX_EPOCH;
        store
            .write(|session| session.record(at, "started", None, &json!({})))
            .unwrap();
        for change in ["UPDATE record SET event = 'x'", "DELETE FROM record"] {
            assert!(
                store
                    .write(|session| Ok(session.tx.execute(change, [])?))
                    .is_err()
            );
        }
        let (entries, more) = store
            .read(|session| session.entries(None, None, 10))
            .unwrap();
        assert_eq!((entries.len(), more), (1, false));
    }
}
