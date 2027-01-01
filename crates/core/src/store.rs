//! What Gate keeps: accounts, runs, calls, events and the record.

use crate::ai::KeptAi;
use crate::call::AccountRef;
use crate::convert;
use crate::ledger::Entry;
use crate::names::{AccountId, AiId, CallId, ReceiverName};
use crate::request::{Content, Kept, KeptEvent, Stage};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Target;
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const FORMAT: i64 = 8;

/// Called after each commit. Tests stop the process there, to see that Gate
/// can be stopped between any two steps.
pub type Watch = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Store {
    db: Mutex<Connection>,
    watch: Option<Watch>,
}

/// What one transaction can read and write.
pub(crate) struct Session<'a> {
    pub(crate) tx: Transaction<'a>,
}

/// An account as Gate keeps it. Its keys are in the vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Account {
    pub name: String,
    pub kind: String,
    /// New with every connecting, so that a pass for one account never counts
    /// for another that took its name.
    pub connection: String,
    pub identity: String,
    /// What the person gave with an account whose kind takes that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Value>,
    pub profile: Value,
    pub shows: Value,
    pub connected: Timestamp,
    /// Up to where the direct conversation was taken.
    pub caught_up: Option<String>,
    /// When Gate last knew that it was listening.
    pub heard: Option<Timestamp>,
}

impl Account {
    pub fn named(&self) -> AccountRef {
        AccountRef {
            id: self.connection.as_str().into(),
            name: self.name.clone(),
        }
    }
}

/// What one account lost, for one receiver.
pub(crate) struct Lost {
    pub receiver: String,
    pub service: String,
    pub account: AccountRef,
    pub from: Timestamp,
    pub to: Timestamp,
}

#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub id: String,
    pub subject: String,
    pub opened: Timestamp,
    pub closed: Option<Timestamp>,
}

impl Store {
    /// Opens what is kept in `data`, and carries over what an earlier version
    /// left there. What only somebody else still needs of it goes to `home`.
    pub fn open(data: &Path, home: &Path, now: Timestamp, watch: Option<Watch>) -> Result<Self> {
        let mut db = connect(data)?;
        {
            let session = Session {
                tx: db.transaction_with_behavior(TransactionBehavior::Immediate)?,
            };
            match format(&session.tx)? {
                0 => {
                    session.tx.execute_batch(SCHEMA)?;
                    session.tx.execute_batch(CALLS_AND_EVENTS)?;
                    session.tx.execute_batch(AIS)?;
                    session.tx.execute_batch(ENDED_ACCOUNTS)?;
                }
                FORMAT => {}
                older => convert::from(&session, older, home, now)?,
            }
            session.tx.pragma_update(None, "user_version", FORMAT)?;
            session.tx.commit()?;
        }
        Ok(Self {
            db: Mutex::new(db),
            watch,
        })
    }

    /// Opens what a Gate keeps, whether it runs or not, and carries nothing
    /// over. Nothing where there is nothing yet.
    pub fn beside(data: &Path) -> Result<Option<Self>> {
        if !data.join(FILE).try_exists()? {
            return Ok(None);
        }
        let db = connect(data)?;
        match format(&db)? {
            FORMAT => Ok(Some(Self {
                db: Mutex::new(db),
                watch: None,
            })),
            _ => Err(GateError::UnsupportedData),
        }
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
        // It reports only in its answer that somebody kept it from finishing.
        let busy: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        match busy {
            true => Err(GateError::Storage("the log could not be emptied".into())),
            false => Ok(()),
        }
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

const FILE: &str = "gate.sqlite3";

fn connect(data: &Path) -> Result<Connection> {
    let db = Connection::open(data.join(FILE))?;
    db.busy_timeout(Duration::from_secs(20))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // What was recorded must outlive a power failure: the action that
    // follows it does.
    db.pragma_update(None, "synchronous", "FULL")?;
    db.pragma_update(None, "fullfsync", true)?;
    db.pragma_update(None, "secure_delete", true)?;
    Ok(db)
}

fn format(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

const SCHEMA: &str = "
CREATE TABLE settled (name TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE accounts (name TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE runs (
    id TEXT PRIMARY KEY, subject TEXT NOT NULL, opened INTEGER NOT NULL, closed INTEGER,
    token TEXT);
CREATE TABLE keys (
    subject TEXT NOT NULL, key TEXT NOT NULL, digest TEXT NOT NULL, request INTEGER NOT NULL,
    PRIMARY KEY (subject, key));
CREATE TABLE contents (
    request INTEGER PRIMARY KEY, created INTEGER NOT NULL, body TEXT NOT NULL,
    reads INTEGER NOT NULL DEFAULT 0);
CREATE TABLE seen (
    id TEXT PRIMARY KEY, at INTEGER NOT NULL, account TEXT NOT NULL, position TEXT);
CREATE TABLE left_as (
    connection TEXT NOT NULL, item TEXT NOT NULL, at INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY (connection, item));
CREATE TABLE record (
    n INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, event TEXT NOT NULL,
    request INTEGER, entry TEXT NOT NULL);
CREATE INDEX record_of_request ON record (request, n);
CREATE TRIGGER record_is_only_added_to BEFORE UPDATE ON record
BEGIN SELECT RAISE(ABORT, 'the record is only added to'); END;
CREATE TRIGGER record_is_never_removed BEFORE DELETE ON record
BEGIN SELECT RAISE(ABORT, 'the record is only added to'); END;";

/// What a Gate that judged for itself did not have.
pub(crate) const CALLS_AND_EVENTS: &str = "
CREATE TABLE calls (
    id INTEGER PRIMARY KEY AUTOINCREMENT, subject TEXT NOT NULL, state TEXT NOT NULL,
    digest TEXT NOT NULL, asked_as TEXT, connection TEXT NOT NULL, reference TEXT,
    open INTEGER NOT NULL, body TEXT NOT NULL);
CREATE INDEX calls_of_subject ON calls (subject);
CREATE INDEX calls_by_digest ON calls (subject, digest);
CREATE INDEX calls_asked_as ON calls (subject, asked_as);
CREATE INDEX open_calls ON calls (open) WHERE open;
CREATE INDEX calls_by_reference ON calls (connection, reference);
CREATE TABLE events (
    n INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL, at INTEGER NOT NULL,
    account TEXT NOT NULL, place TEXT, ready INTEGER NOT NULL, droppable INTEGER NOT NULL,
    body TEXT NOT NULL);
CREATE INDEX events_by_id ON events (id);
CREATE INDEX unready_events ON events (place, n) WHERE NOT ready;
CREATE TABLE receivers (name TEXT PRIMARY KEY);
CREATE TABLE awaiting (
    receiver TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (receiver, n)) WITHOUT ROWID;
CREATE INDEX awaiting_event ON awaiting (n);";

/// What no Gate had that let in only runs. The columns beside the body are
/// digests, to find an AI by.
pub(crate) const AIS: &str = "
CREATE TABLE ais (
    id TEXT PRIMARY KEY, code TEXT NOT NULL UNIQUE, access TEXT UNIQUE, family TEXT UNIQUE,
    body TEXT NOT NULL);";

/// What a Gate did not have that forgot what was disconnected.
pub(crate) const ENDED_ACCOUNTS: &str = "
CREATE TABLE ended_accounts (
    n INTEGER PRIMARY KEY AUTOINCREMENT, connection TEXT NOT NULL UNIQUE, body TEXT NOT NULL);";

/// What is still known of an account that was taken out.
#[derive(Serialize, Deserialize)]
pub(crate) struct EndedAccount {
    pub name: String,
    pub kind: String,
    pub connection: String,
    pub ended: Timestamp,
}

/// What an AI can be found by.
pub(crate) enum AiBy {
    Code,
    Access,
    Family,
}

/// Stands for whoever is named first, as long as no receiver ever was.
const NOBODY: &str = "";

pub(crate) fn decode<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| GateError::Storage("unreadable entry".into()))
}

pub(crate) fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| GateError::Storage("unwritable entry".into()))
}

pub(crate) fn time(at: i64) -> Timestamp {
    Timestamp::from_millisecond(at).unwrap_or(Timestamp::UNIX_EPOCH)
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
    ) -> Result<(Vec<Entry>, bool)> {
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
            entries.push(Entry {
                n: n.unsigned_abs(),
                at: time(at),
                event,
                call: request.map(CallId::from),
                detail: decode(&entry)?,
            });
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

    /// Takes it out, and keeps no more of it than whose name and id it was.
    pub fn end_account(&self, account: &Account, now: Timestamp) -> Result<()> {
        let ended = EndedAccount {
            name: account.name.clone(),
            kind: account.kind.clone(),
            connection: account.connection.clone(),
            ended: now,
        };
        self.tx.execute(
            "INSERT INTO ended_accounts (connection, body) VALUES (?1, ?2)",
            params![ended.connection, encode(&ended)?],
        )?;
        self.tx
            .execute("DELETE FROM accounts WHERE name = ?1", [&account.name])?;
        self.tx.execute(
            "DELETE FROM left_as WHERE connection = ?1",
            [&account.connection],
        )?;
        Ok(())
    }

    /// In the order in which they ended.
    pub fn ended_accounts(&self) -> Result<Vec<EndedAccount>> {
        let mut statement = self
            .tx
            .prepare("SELECT body FROM ended_accounts ORDER BY n")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| decode(&row?)).collect()
    }

    pub fn open_run(&self, run: &Run, token: &str) -> Result<()> {
        self.tx.execute(
            "INSERT INTO runs (id, subject, opened, token) VALUES (?1, ?2, ?3, ?4)",
            params![run.id, run.subject, run.opened.as_millisecond(), token],
        )?;
        Ok(())
    }

    /// The run a token was made for, by the hash of the token.
    pub fn run_by(&self, token: &str) -> Result<Run> {
        self.runs("token = ?1", [token])?
            .pop()
            .ok_or(GateError::UnknownRun)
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

    pub fn save_ai(&self, ai: &KeptAi) -> Result<()> {
        let passes = ai.passes.as_ref();
        self.tx.execute(
            "INSERT INTO ais (id, code, access, family, body) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET access = excluded.access,
             family = excluded.family, body = excluded.body",
            params![
                ai.id,
                ai.code,
                passes.map(|passes| &passes.access),
                passes.map(|passes| &passes.family),
                encode(ai)?
            ],
        )?;
        Ok(())
    }

    /// The AI of this id, while it is let in.
    pub fn ai(&self, id: &AiId, now: Timestamp) -> Result<KeptAi> {
        self.some_ais("id = ?1", [id.as_str()])?
            .pop()
            .filter(|ai| ai.is_let_in(now))
            .ok_or(GateError::UnknownAi)
    }

    /// The AI one of whose secrets has this digest.
    pub fn ai_by(&self, by: AiBy, digest: &str) -> Result<Option<KeptAi>> {
        let which = match by {
            AiBy::Code => "code = ?1",
            AiBy::Access => "access = ?1",
            AiBy::Family => "family = ?1",
        };
        Ok(self.some_ais(which, [digest])?.pop())
    }

    /// Every AI, those that ended among them.
    pub fn ais(&self) -> Result<Vec<KeptAi>> {
        self.some_ais("TRUE", [])
    }

    fn some_ais(&self, which: &str, values: impl rusqlite::Params) -> Result<Vec<KeptAi>> {
        let sql = format!("SELECT body FROM ais WHERE {which}");
        let mut statement = self.tx.prepare(&sql)?;
        let rows = statement.query_map(values, |row| row.get::<_, String>(0))?;
        rows.map(|row| decode(&row?)).collect()
    }

    pub fn add_call(&self, call: &mut Kept, content: &Content) -> Result<()> {
        self.tx.execute(
            "INSERT INTO calls (subject, state, digest, connection, open, body)
             VALUES (?1, '', '', ?2, 1, '')",
            params![call.subject, call.account.id.as_str()],
        )?;
        call.id = self.tx.last_insert_rowid();
        self.tx.execute(
            "INSERT INTO contents (request, created, reads, body) VALUES (?1, ?2, ?3, ?4)",
            params![
                call.id,
                call.created.as_millisecond(),
                call.only_reads(),
                encode(content)?
            ],
        )?;
        self.save_call(call)
    }

    pub fn save_call(&self, call: &Kept) -> Result<()> {
        self.tx.execute(
            "UPDATE calls SET state = ?2, reference = ?3, open = ?4, body = ?5, digest = ?6,
             asked_as = ?7 WHERE id = ?1",
            params![
                call.id,
                call.stage.name(),
                call.reference.as_ref().map(|reference| &reference.id),
                call.is_open(),
                encode(call)?,
                call.digest,
                call.asked_as,
            ],
        )?;
        Ok(())
    }

    pub fn call(&self, id: i64) -> Result<Kept> {
        self.calls("id = ?1", [id], 1)?
            .0
            .pop()
            .ok_or(GateError::UnknownRequest)
    }

    /// The calls Gate still has something to do for, oldest first.
    pub fn open_calls(&self) -> Result<Vec<Kept>> {
        let mut found = self.calls("open", [], usize::MAX)?.0;
        found.reverse();
        Ok(found)
    }

    /// Whether something may just have been done over a connection without
    /// Gate knowing it yet: while it is sent, and where `also` says so, while
    /// Gate still looks for it.
    pub fn is_unsettled(&self, connection: &str, also: bool) -> Result<bool> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM calls WHERE open AND connection = ?1
             AND (state = 'sending' OR ?2 AND state = 'unknown'))",
            params![connection, also],
            |row| row.get(0),
        )?)
    }

    /// The latest calls, newest first, and whether there are more.
    pub fn list_calls(
        &self,
        subject: Option<&str>,
        stages: &[Stage],
        key: Option<&str>,
        but_readings: bool,
        but_tools: &[String],
        limit: usize,
    ) -> Result<(Vec<Kept>, bool)> {
        let stages: Vec<_> = stages.iter().map(|stage| stage.name()).collect();
        let whose = match subject {
            Some(_) => "subject = ?1",
            None => "?1 IS NULL",
        };
        self.calls(
            &format!(
                "{whose} AND (?2 = '[]' OR state IN (SELECT value FROM json_each(?2)))
                 AND (?3 IS NULL OR id IN (SELECT request FROM keys WHERE key = ?3 AND {whose}))
                 AND NOT (?4 AND json_extract(body, '$.known.reads_only') IS TRUE)
                 AND json_extract(body, '$.tool') NOT IN (SELECT value FROM json_each(?5))"
            ),
            params![
                subject,
                json!(stages).to_string(),
                key,
                but_readings,
                json!(but_tools).to_string(),
            ],
            limit,
        )
    }

    /// The latest call for the same resolved action and the same work that was
    /// or may yet be carried out.
    pub fn same_call(&self, subject: &str, digest: &str) -> Result<Option<Kept>> {
        // With OR in place of UNION all that a subject ever asked for is read.
        let which = "id IN (SELECT id FROM calls WHERE subject = ?1 AND digest = ?2
                    UNION SELECT id FROM calls WHERE subject = ?1 AND asked_as = ?2)
             AND state NOT IN ('stopped', 'expired', 'withdrawn', 'failed')";
        // A later one that ended would hide the one that still waits.
        let open = format!("open AND {which}");
        if let Some(call) = self.calls(&open, [subject, digest], 1)?.0.pop() {
            return Ok(Some(call));
        }
        Ok(self.calls(which, [subject, digest], 1)?.0.pop())
    }

    fn calls(
        &self,
        which: &str,
        values: impl rusqlite::Params,
        limit: usize,
    ) -> Result<(Vec<Kept>, bool)> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT id, body FROM calls WHERE {which} ORDER BY id DESC LIMIT {}",
            most(limit)
        ))?;
        let rows = statement.query_map(values, |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (id, body) = row?;
            let mut call: Kept = decode(&body)?;
            call.id = id;
            found.push(call);
        }
        let more = found.len() > limit;
        found.truncate(limit);
        Ok((found, more))
    }

    /// Where calls for this account went, the latest first, each as the last of
    /// them knew it.
    pub fn places(&self, connection: &str) -> Result<Vec<Target>> {
        let mut statement = self.tx.prepare(
            "SELECT target.value, MAX(calls.id) AS latest
             FROM calls, json_each(calls.body, '$.known.targets') AS target
             WHERE connection = ?1 AND target.type = 'object'
             GROUP BY json_extract(target.value, '$.id') ORDER BY latest DESC",
        )?;
        let rows = statement.query_map([connection], |row| row.get::<_, String>(0))?;
        rows.map(|row| decode(&row?)).collect()
    }

    /// References that belong to other calls.
    pub fn taken(&self, not: i64) -> Result<Vec<String>> {
        let mut statement = self
            .tx
            .prepare("SELECT reference FROM calls WHERE id <> ?1 AND reference IS NOT NULL")?;
        let rows = statement.query_map([not], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The latest call whose action the service knows under this reference.
    pub fn call_of(&self, connection: &str, reference: &str) -> Result<Option<i64>> {
        Ok(self
            .tx
            .query_row(
                "SELECT id FROM calls WHERE connection = ?1 AND reference = ?2 ORDER BY id DESC LIMIT 1",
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

    /// Removes what was written before then, for calls that are settled. What
    /// was read can be read again, so that it goes sooner. Returns how many
    /// others there were.
    pub fn remove_contents(&self, before: Timestamp, read: Timestamp) -> Result<usize> {
        const SETTLED: &str = "request NOT IN (SELECT id FROM calls WHERE open)";
        self.tx.execute(
            &format!("DELETE FROM contents WHERE reads AND created < ?1 AND {SETTLED}"),
            [read.as_millisecond()],
        )?;
        Ok(self.tx.execute(
            &format!("DELETE FROM contents WHERE NOT reads AND created < ?1 AND {SETTLED}"),
            [before.as_millisecond()],
        )?)
    }

    /// The call this key stands for, with the digest it was used for.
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

    /// Who is offered what arrives.
    pub fn receivers(&self) -> Result<Vec<String>> {
        let mut statement = self
            .tx
            .prepare("SELECT name FROM receivers ORDER BY name")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adds receivers. The first ones get what arrived before there was any,
    /// later ones what arrives from now on.
    pub fn register(&self, names: &[ReceiverName]) -> Result<()> {
        let first = self.receivers()?.is_empty();
        for name in names {
            self.tx.execute(
                "INSERT OR IGNORE INTO receivers (name) VALUES (?1)",
                [name.as_str()],
            )?;
            if first {
                self.tx.execute(
                    "INSERT OR IGNORE INTO awaiting (receiver, n)
                     SELECT ?1, n FROM awaiting WHERE receiver = ?2",
                    [name.as_str(), NOBODY],
                )?;
            }
        }
        if first && !names.is_empty() {
            self.tx
                .execute("DELETE FROM awaiting WHERE receiver = ?1", [NOBODY])?;
        }
        Ok(())
    }

    /// Keeps something that arrived for every receiver, or for the one named.
    pub fn queue(&self, event: &KeptEvent, droppable: bool, only: Option<&str>) -> Result<()> {
        self.tx.execute(
            "INSERT INTO events (id, at, account, place, ready, droppable, body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.id,
                event.arrived.as_millisecond(),
                event.account.id.as_str(),
                event.place,
                event.ready,
                droppable,
                encode(event)?,
            ],
        )?;
        let n = self.tx.last_insert_rowid();
        let mut receivers = match only {
            Some(only) => vec![only.to_owned()],
            None => self.receivers()?,
        };
        if receivers.is_empty() {
            receivers.push(NOBODY.into());
        }
        for receiver in receivers {
            self.tx.execute(
                "INSERT INTO awaiting (receiver, n) VALUES (?1, ?2)",
                params![receiver, n],
            )?;
        }
        Ok(())
    }

    pub fn save_event(&self, event: &KeptEvent) -> Result<()> {
        self.tx.execute(
            "UPDATE events SET ready = ?2, body = ?3 WHERE n = ?1",
            params![event.n, event.ready, encode(event)?],
        )?;
        Ok(())
    }

    pub fn event(&self, n: i64) -> Result<Option<KeptEvent>> {
        Ok(self.events("n = ?1", [n], 1)?.pop())
    }

    /// Everything that waits for somebody, oldest first.
    pub fn all_events(&self) -> Result<Vec<KeptEvent>> {
        self.events("TRUE", [], usize::MAX)
    }

    /// The oldest events this receiver has not confirmed, out of those that
    /// were let through.
    pub fn offered(&self, receiver: &str, limit: usize) -> Result<Vec<KeptEvent>> {
        self.events(
            "ready AND n IN (SELECT n FROM awaiting WHERE receiver = ?1)",
            [receiver],
            limit,
        )
    }

    /// Whether this receiver has yet to confirm something up to `mark` that
    /// it could.
    pub fn owes(&self, receiver: &str, mark: u64) -> Result<bool> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM awaiting JOIN events USING (n)
             WHERE receiver = ?1 AND ready AND n <= ?2)",
            params![receiver, i64::try_from(mark).unwrap_or(i64::MAX)],
            |row| row.get(0),
        )?)
    }

    /// What is kept back from this receiver up to `mark`.
    pub fn held(&self, receiver: &str, mark: u64) -> Result<Vec<KeptEvent>> {
        self.events(
            "NOT ready AND n <= ?2 AND n IN (SELECT n FROM awaiting WHERE receiver = ?1)",
            params![receiver, i64::try_from(mark).unwrap_or(i64::MAX)],
            usize::MAX,
        )
    }

    /// The oldest event of each place that was not let through yet.
    pub fn unready(&self) -> Result<Vec<i64>> {
        let mut statement = self.tx.prepare(
            "SELECT min(n) FROM events WHERE NOT ready GROUP BY ifnull(place, 'n:' || n)",
        )?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn is_held_up(&self, place: Option<&str>) -> Result<bool> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE NOT ready AND place = ?1)",
            [place],
            |row| row.get(0),
        )?)
    }

    /// The number of the last event there ever was.
    pub fn mark(&self) -> Result<u64> {
        let last: Option<i64> = self
            .tx
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(last.unwrap_or_default().unsigned_abs())
    }

    fn events(
        &self,
        which: &str,
        values: impl rusqlite::Params,
        limit: usize,
    ) -> Result<Vec<KeptEvent>> {
        let mut statement = self.tx.prepare(&format!(
            "SELECT n, id, at, place, ready, body FROM events WHERE {which} ORDER BY n LIMIT {}",
            i64::try_from(limit).unwrap_or(i64::MAX)
        ))?;
        let rows = statement.query_map(values, |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (n, id, arrived, place, ready, body) = row?;
            found.push(KeptEvent {
                n,
                id,
                arrived: time(arrived),
                place,
                ready,
                ..decode(&body)?
            });
        }
        Ok(found)
    }

    /// Notes that a receiver has an event. False where it was not offered it.
    pub fn confirm(&self, receiver: &str, id: &str) -> Result<bool> {
        let confirmed = self.tx.execute(
            "DELETE FROM awaiting WHERE receiver = ?1
             AND n IN (SELECT n FROM events WHERE id = ?2 AND ready)",
            [receiver, id],
        )? > 0;
        if confirmed {
            self.tx.execute(
                "DELETE FROM events WHERE id = ?1 AND n NOT IN (SELECT n FROM awaiting)",
                [id],
            )?;
        }
        Ok(confirmed)
    }

    /// Takes an event out for everybody.
    pub fn remove_event(&self, n: i64) -> Result<()> {
        self.tx.execute("DELETE FROM awaiting WHERE n = ?1", [n])?;
        self.tx.execute("DELETE FROM events WHERE n = ?1", [n])?;
        Ok(())
    }

    /// Drops, for each receiver, the oldest droppable events beyond `most`,
    /// those of the accounts in `spared` aside.
    pub fn drop_events(&self, most: usize, spared: &[&str]) -> Result<Vec<Lost>> {
        let mut receivers = self.receivers()?;
        if receivers.is_empty() {
            receivers.push(NOBODY.into());
        }
        let spared = json!(spared).to_string();
        let most = i64::try_from(most).unwrap_or(i64::MAX);
        let mut lost = Vec::new();
        for receiver in receivers {
            let mut statement = self.tx.prepare(
                "SELECT n, at, body FROM awaiting JOIN events USING (n)
                 WHERE receiver = ?1 AND droppable
                 AND account NOT IN (SELECT value FROM json_each(?2))
                 ORDER BY n DESC LIMIT -1 OFFSET ?3",
            )?;
            let rows = statement.query_map(params![receiver, spared, most], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
            })?;
            let mut by_account: BTreeMap<AccountId, Lost> = BTreeMap::new();
            for row in rows {
                let (n, at, body): (i64, i64, String) = row?;
                let event: KeptEvent = decode(&body)?;
                let at = time(at);
                let one = by_account
                    .entry(event.account.id.clone())
                    .or_insert_with(|| Lost {
                        receiver: receiver.clone(),
                        service: event.service,
                        account: event.account,
                        from: at,
                        to: at,
                    });
                one.from = one.from.min(at);
                one.to = one.to.max(at);
                self.tx.execute(
                    "DELETE FROM awaiting WHERE receiver = ?1 AND n = ?2",
                    params![receiver, n],
                )?;
            }
            lost.extend(by_account.into_values());
        }
        if !lost.is_empty() {
            self.remove_unawaited()?;
        }
        Ok(lost)
    }

    /// Takes out the gap of dropped events a receiver has not confirmed, and
    /// returns its start.
    pub fn take_gap(&self, receiver: &str, account: &AccountId) -> Result<Option<Timestamp>> {
        let found = self.events(
            "account = ?2 AND NOT droppable AND json_extract(body, '$.kind') = 'gap'
             AND json_extract(body, '$.body.why') = 'dropped'
             AND n IN (SELECT n FROM awaiting WHERE receiver = ?1)",
            [receiver, account.as_str()],
            1,
        )?;
        let Some(gap) = found.into_iter().next() else {
            return Ok(None);
        };
        self.tx.execute(
            "DELETE FROM awaiting WHERE receiver = ?1 AND n = ?2",
            params![receiver, gap.n],
        )?;
        self.remove_unawaited()?;
        Ok(gap.body["from"].as_str().and_then(|from| from.parse().ok()))
    }

    fn remove_unawaited(&self) -> Result<()> {
        self.tx.execute(
            "DELETE FROM events WHERE n NOT IN (SELECT n FROM awaiting)",
            [],
        )?;
        Ok(())
    }
}

fn most(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1)
}

/// How long the identities of confirmed events are kept.
pub(crate) const SEEN_KEPT: SignedDuration = SignedDuration::from_hours(90 * 24);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_can_be_added_to_but_neither_changed_nor_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let at = Timestamp::UNIX_EPOCH;
        let store = Store::open(dir.path(), dir.path(), at, None).unwrap();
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
