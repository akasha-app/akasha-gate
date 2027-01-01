//! Carries over what an earlier Gate kept. Everything happens in one
//! transaction, so that a stop leaves the old or the new.

use crate::call::{AccountRef, Author, Caller, Known, Said};
use crate::event::EventKind;
use crate::request::{Kept, KeptEvent, Stage, whose};
use crate::store::{AIS, Account, CALLS_AND_EVENTS, ENDED_ACCOUNTS, Session, decode, encode, time};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{ActsAs, Claimed, Reach, Reference, Target, Who};
use akasha_gate_vault::root;
use jiff::Timestamp;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

/// Names the rules were written with, for whoever takes the rules over.
const NAMES: &str = "rules-names.json";

pub(crate) fn from(session: &Session, format: i64, home: &Path, now: Timestamp) -> Result<()> {
    match format {
        2..=5 => judgements(session, format, home, now)?,
        6 | 7 => {}
        _ => return Err(GateError::UnsupportedData),
    }
    if format < 7 {
        session.tx.execute_batch(AIS)?;
    }
    Ok(session.tx.execute_batch(ENDED_ACCOUNTS)?)
}

/// From a Gate that still judged for itself.
fn judgements(session: &Session, format: i64, home: &Path, now: Timestamp) -> Result<()> {
    let tx = &session.tx;
    if format < 5 {
        tx.execute_batch(
            "CREATE TABLE left_as (
                 connection TEXT NOT NULL, item TEXT NOT NULL, at INTEGER NOT NULL,
                 body TEXT NOT NULL, PRIMARY KEY (connection, item));
             DROP TABLE IF EXISTS signs;
             DROP TABLE IF EXISTS latest;",
        )?;
    }
    tx.execute_batch(CALLS_AND_EVENTS)?;
    tx.execute_batch(
        "ALTER TABLE runs ADD COLUMN token TEXT;
         ALTER TABLE contents ADD COLUMN reads INTEGER NOT NULL DEFAULT 0;",
    )?;
    let accounts = accounts(session)?;
    close_runs(session, now)?;
    arrivals(session, &accounts)?;
    requests(session, now)?;
    names(session, home)?;
    tx.execute_batch(
        "DROP TABLE requests;
         DROP TABLE arrivals;
         DROP TABLE words;
         DROP TABLE notices;
         DROP TABLE pins;
         DELETE FROM settled;",
    )?;
    // Nobody listens there any more. What stays behind leads nowhere.
    let entrances = root::local(home).join("entrances");
    let _ = std::fs::remove_file(entrances.join("akasha.sock"));
    let _ = std::fs::remove_dir_all(entrances.join("runs"));
    Ok(())
}

/// What an account is shown as had a shape of its own at GitHub.
fn accounts(session: &Session) -> Result<Vec<Account>> {
    let mut accounts = session.accounts()?;
    for account in &mut accounts {
        if let Some(user) = account.shows["user"].as_str() {
            account.shows = json!({ "person": { "id": user, "name": user } });
            session.save_account(account)?;
        }
    }
    Ok(accounts)
}

/// The door each of them had is gone.
fn close_runs(session: &Session, now: Timestamp) -> Result<()> {
    for run in session.open_runs()? {
        session.close_run(&run.id, now)?;
        let entry = json!({ "run": run.id, "why": "gate_changed" });
        session.record(now, "run_closed", None, &entry)?;
    }
    Ok(())
}

fn names(session: &Session, home: &Path) -> Result<()> {
    let mut statement = session
        .tx
        .prepare("SELECT connection, name, target FROM pins ORDER BY connection, name")?;
    let rows = statement.query_map([], |row| {
        let (connection, name, id): (String, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok(json!({ "connection": connection, "name": name, "id": id }))
    })?;
    let names = rows.collect::<Result<Vec<_>, _>>()?;
    if names.is_empty() {
        return Ok(());
    }
    root::replace(&home.join(NAMES), encode(&names)?.as_bytes())
}

#[derive(Deserialize)]
struct Request {
    subject: String,
    entrance: String,
    account: String,
    connection: String,
    action: String,
    #[serde(default, rename = "as")]
    acts_as: Option<ActsAs>,
    summary: String,
    target: Target,
    #[serde(default)]
    thread: Option<String>,
    reach: Option<Reach>,
    class: String,
    notifies: Vec<String>,
    reason: Option<String>,
    state: String,
    why: Option<String>,
    outcome: Option<Reference>,
    mark: String,
    digest: String,
    created: Timestamp,
    updated: Timestamp,
    sent_at: Option<Timestamp>,
    round: u32,
    unattended: bool,
    looked: bool,
    earlier: Option<i64>,
    #[serde(default)]
    goes_on: bool,
}

impl Request {
    fn caller(&self) -> Caller {
        let run = self.entrance.strip_prefix("run:");
        Caller::Run {
            id: run.unwrap_or_default().into(),
            subject: self.subject.clone(),
        }
    }

    /// Nothing is known of an account that was removed.
    fn service(&self, accounts: &[Account]) -> String {
        accounts
            .iter()
            .find(|account| account.connection == self.connection)
            .map_or_else(String::new, |account| account.kind.clone())
    }
}

fn key_of(session: &Session, request: i64) -> Result<Option<String>> {
    let sql = "SELECT min(key) FROM keys WHERE request = ?1";
    Ok(session.tx.query_row(sql, [request], |row| row.get(0))?)
}

/// How a request that stood so stands now, and whether it ends by that.
fn stage(state: &str) -> Result<(Stage, bool)> {
    Ok(match state {
        "judging" | "waiting" | "approved" => (Stage::Expired, true),
        "refused" => (Stage::Stopped, false),
        "expired" => (Stage::Expired, false),
        "withdrawn" => (Stage::Withdrawn, false),
        "sending" => (Stage::Sending, false),
        "done" => (Stage::Done, false),
        "failed" => (Stage::Failed, false),
        "unknown" => (Stage::Unknown, false),
        _ => return Err(GateError::Storage("unreadable entry".into())),
    })
}

fn requests(session: &Session, now: Timestamp) -> Result<()> {
    let accounts = session.accounts()?;
    let mut statement = session
        .tx
        .prepare("SELECT id, body FROM requests ORDER BY id")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (id, body): (i64, String) = (row.get(0)?, row.get(1)?);
        let request: Request = decode(&body)?;
        let (stage, ended) = stage(&request.state)?;
        let service = request.service(&accounts);
        let key = key_of(session, id)?;
        let mut call = Kept {
            id,
            caller: request.caller(),
            subject: request.subject,
            service,
            account: AccountRef {
                id: request.connection.as_str().into(),
                name: request.account,
            },
            tool: request.action,
            known: Some(Known {
                reads_only: Some(false),
                reaches_others: match request.class.as_str() {
                    "private" | "final" => Some(false),
                    _ => None,
                },
                undo: (request.class == "private").then_some(true),
                targets: Some(vec![Target {
                    thread: request.thread,
                    ..request.target
                }]),
                reach: request.reach,
                acts_as: request.acts_as,
                notifies: Some(
                    request
                        .notifies
                        .into_iter()
                        .map(|name| Who {
                            id: name.trim_start_matches('@').into(),
                            name: Some(name),
                        })
                        .collect(),
                ),
                summary: Some(request.summary),
                shows: None,
                text_at: None,
            }),
            claimed: Claimed::default(),
            said: Said {
                reason: request.reason,
                key,
                goes_on: request.goes_on,
                until: None,
            },
            stage,
            hook: (stage == Stage::Stopped).then(|| "gate".into()),
            code: request.why.filter(|_| !ended),
            round: request.round,
            answered: Vec::new(),
            asked: request.created,
            planned: request.created,
            replan: None,
            rewritten_by: Vec::new(),
            withheld: false,
            result_replaced: false,
            mark: request.mark,
            digest: request.digest,
            asked_as: None,
            reference: request.outcome,
            created: request.created,
            updated: if ended { now } else { request.updated },
            sent_at: request.sent_at,
            unattended: request.unattended,
            put_off: false,
            looked: request.looked,
            earlier: request.earlier,
        };
        session.tx.execute(
            "INSERT INTO calls (id, subject, state, digest, connection, open, body)
             VALUES (?1, ?2, '', '', ?3, 1, '')",
            params![id, call.subject, call.account.id.as_str()],
        )?;
        if ended {
            call.unattended = true;
            let entry = json!({ "state": call.stage.name() });
            session.record(now, "state", Some(id), &entry)?;
            session.queue(
                &call.outcome(session.content(id)?.as_ref(), now),
                false,
                None,
            )?;
        }
        session.save_call(&call)?;
    }
    Ok(())
}

/// An outcome named its request and little else.
fn tell_whose(
    session: &Session,
    accounts: &[Account],
    event: &mut KeptEvent,
    call: i64,
) -> Result<()> {
    let sql = "SELECT body FROM requests WHERE id = ?1";
    let body: Option<String> = session
        .tx
        .query_row(sql, [call], |row| row.get(0))
        .optional()?;
    let Some(body) = body else { return Ok(()) };
    let request: Request = decode(&body)?;
    event.service = request.service(accounts);
    event.body["caller"] = json!(request.caller());
    event.body["key"] = json!(key_of(session, call)?);
    event.account = AccountRef {
        id: request.connection.into(),
        name: request.account,
    };
    Ok(())
}

fn arrivals(session: &Session, accounts: &[Account]) -> Result<()> {
    let mut statement = session
        .tx
        .prepare("SELECT id, at, account, droppable, body FROM arrivals ORDER BY n")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (id, at, name): (String, i64, Option<String>) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let (droppable, body): (bool, String) = (row.get(3)?, row.get(4)?);
        let account = accounts
            .iter()
            .find(|account| Some(&account.name) == name.as_ref());
        let mut event = arrival(id, time(at), account, name, decode(&body)?);
        if let Some(call) = event.call {
            tell_whose(session, accounts, &mut event, call)?;
        }
        session.queue(&event, droppable, None)?;
    }
    Ok(())
}

fn arrival(
    id: String,
    arrived: Timestamp,
    account: Option<&Account>,
    name: Option<String>,
    mut body: Value,
) -> KeptEvent {
    let mut take = |field: &str| {
        body.as_object_mut()
            .and_then(|fields| fields.remove(field))
            .unwrap_or_default()
    };
    let word = |value: Value| value.as_str().map(String::from);
    let kind = match take("kind").as_str() {
        Some("message") => EventKind::Message,
        Some("edit") => EventKind::Edit,
        Some("delete") => EventKind::Delete,
        Some("change") => EventKind::Change,
        Some("gap") => EventKind::Gap,
        _ => EventKind::Outcome,
    };
    let at = word(take("at"))
        .and_then(|at| at.parse().ok())
        .unwrap_or(arrived);
    let account_ref = account.map_or_else(
        || AccountRef {
            id: "".into(),
            name: name.unwrap_or_default(),
        },
        Account::named,
    );
    let service = account.map_or_else(String::new, |account| account.kind.clone());
    if matches!(kind, EventKind::Gap | EventKind::Outcome) {
        let mut event = KeptEvent::of_gate(id, account_ref, kind, at, Value::Null);
        event.arrived = arrived;
        event.service = service;
        if kind == EventKind::Outcome {
            let request = take("request");
            event.call = request.as_i64();
            event.account.name = word(take("account")).unwrap_or_default();
            let (tool, why) = (take("action"), take("why"));
            let stage = stage(take("state").as_str().unwrap_or_default());
            let stage = stage.map_or(Stage::Expired, |(stage, _)| stage);
            take("decided");
            take("told");
            body["call"] = request.to_string().into();
            body["tool"] = tool;
            body["code"] = why;
            body["withheld"] = false.into();
            body["state"] = match stage {
                Stage::Done => "done",
                Stage::Stopped => "stopped",
                Stage::Unknown => "unknown",
                _ => "failed",
            }
            .into();
            if stage == Stage::Stopped {
                body["hook"] = "gate".into();
            }
        }
        event.body = body;
        return event;
    }
    let (user, user_name) = (word(take("user")), word(take("user_name")));
    let (own, maybe_own) = (word(take("own")), word(take("maybe_own")));
    let below = word(take("below"));
    let (person, doubtful) = (take("person") == true, take("doubtful") == true);
    let who = if kind == EventKind::Change {
        match body["by"].as_str() {
            Some("other") => Author::Other,
            _ => Author::Unknown,
        }
    } else {
        whose(kind, person, doubtful, own.is_some(), &take("by"))
    };
    let place = match kind {
        EventKind::Change => {
            let item = body["item"]["id"].as_str().unwrap_or_default();
            Some(format!("{}/{item}", account_ref.name))
        }
        _ => {
            let named = body["direct"] == true || body["mentions"] == true;
            body["named"] = named.into();
            word(body["conversation"].clone())
        }
    };
    KeptEvent {
        arrived,
        ready: false,
        place,
        service,
        who,
        user,
        name: user_name,
        own,
        maybe_own,
        below,
        ..KeptEvent::of_gate(id, account_ref, kind, at, body)
    }
}
