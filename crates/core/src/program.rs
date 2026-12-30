//! A hook that is a program: a question on its stdin, the answer on its
//! stdout.

use crate::hook::{About, Answer, Asked, Question};
use akasha_gate_connector::service::Target;
use akasha_gate_vault::keys::KEY_VARIABLE;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

/// More than any answer takes, and little enough to hold.
const LONGEST_ANSWER: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct Program {
    pub name: String,
    pub about: Vec<About>,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub patience: Duration,
}

#[derive(Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
enum Said {
    Pass {
        round: Option<u32>,
    },
    Stop {
        round: Option<u32>,
        code: String,
        say: Option<String>,
    },
    Rewrite {
        round: Option<u32>,
        arguments: Option<Value>,
        result: Option<Value>,
        event: Option<Value>,
        say: Option<String>,
    },
}

impl Program {
    /// Nothing where the program failed, which is no consent.
    pub async fn ask(&self, question: &Question) -> Option<Answer> {
        let asking = self.run(question_as_json(question).to_string());
        let said = tokio::time::timeout(self.patience, asking).await.ok()??;
        answer_from(serde_json::from_slice(&said).ok()?, question)
    }

    async fn run(&self, question: String) -> Option<Vec<u8>> {
        let child = Command::new(&self.program)
            .args(&self.arguments)
            // It opens the vault, and no hook is given a key.
            .env_remove(KEY_VARIABLE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // What it prints could quote what it was asked about.
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .ok()?;
        let mut group = Group(child);
        let (mut to, from) = (group.0.stdin.take()?, group.0.stdout.take()?);
        let telling = async move {
            // A program may answer without reading everything.
            let _ = to.write_all(question.as_bytes()).await;
            let _ = to.write_all(b"\n").await;
        };
        let mut said = Vec::new();
        let hearing = async {
            // One more tells an answer that is too long from one that fits.
            let mut from = from.take(LONGEST_ANSWER + 1);
            from.read_to_end(&mut said).await
        };
        let (_, heard) = tokio::join!(telling, hearing);
        if heard.ok()? as u64 > LONGEST_ANSWER {
            return None;
        }
        group.0.wait().await.ok()?.success().then_some(said)
    }
}

/// A program with all that it started. It ends as a whole where nobody waits
/// for the program any more.
struct Group(Child);

impl Drop for Group {
    fn drop(&mut self) {
        // Once the program was waited for there is no ID, which could have
        // become somebody else's.
        let id = self.0.id().and_then(|id| i32::try_from(id).ok());
        if let Some(id) = id {
            // SAFETY: it only sends a signal to the group begun above.
            unsafe { libc::kill(-id, libc::SIGKILL) };
        }
    }
}

fn answer_from(said: Said, question: &Question) -> Option<Answer> {
    let (round, answer) = match said {
        Said::Pass { round } => (round, Answer::Pass),
        Said::Stop { round, code, say } => {
            let code = code.parse().ok()?;
            (round, Answer::Stop { code, say })
        }
        Said::Rewrite {
            round,
            arguments,
            result,
            event,
            say,
        } => {
            let value = match (&question.about, arguments, result, event) {
                (Asked::Out(_), Some(value), None, None)
                | (Asked::Result(..), None, Some(value), None)
                | (Asked::Event(_), None, None, Some(value)) => value,
                _ => return None,
            };
            (round, Answer::Rewrite { value, say })
        }
    };
    round
        .is_none_or(|round| round == question.round)
        .then_some(answer)
}

fn question_as_json(question: &Question) -> Value {
    let mut asked = json!({
        "round": question.round, "asked": question.asked, "until": question.until,
        "heard": question.heard,
    });
    let mut put = |fields: Value| {
        if let (Some(asked), Value::Object(fields)) = (asked.as_object_mut(), fields) {
            asked.extend(fields);
        }
    };
    match &question.about {
        Asked::Out(call) | Asked::Result(call, _) => {
            let mut fields = json!(call);
            fields["call"] = json!(call.id);
            fields["about"] = "out".into();
            fields["id"] = format!("{}@{}", call.id, question.round).into();
            if let Some(known) = &call.known {
                let known_as = &mut fields["known"];
                known_as["as"] = known_as["acts_as"].take();
                if let Some(fields) = known_as.as_object_mut() {
                    fields.remove("acts_as");
                }
                let targets = known.targets.as_ref();
                known_as["targets"] =
                    json!(targets.map(|all| all.iter().map(target).collect::<Vec<_>>()));
            }
            if let Asked::Result(_, outcome) = &question.about {
                fields["about"] = "result".into();
                fields["id"] = format!("{}@{}:result", call.id, question.round).into();
                fields["outcome"] = "done".into();
                fields["result"] = outcome.result.clone();
            }
            put(fields);
        }
        Asked::Event(event) => put(json!({
            "id": format!("{}@{}", event.id, question.round), "about": "event",
            "service": event.service, "account": event.account,
            "provenance": event.provenance, "event": event,
        })),
    }
    asked
}

fn target(target: &Target) -> Value {
    json!({
        "id": target.id, "name": target.name, "within": target.within,
        "complete": !target.unsure, "thread": target.thread,
    })
}
