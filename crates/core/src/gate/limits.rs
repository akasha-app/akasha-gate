//! The rules in force, and how a changed file comes into force.

use super::{Gate, random};
use crate::operation::Asked;
use crate::rules::{self, Pinned, Rule};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Service, Target};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

const HEADING: &str = "# Rules of Akasha Gate. Gate reads this file before every action.\n\n";

/// The rules as last read, with what they were read from.
#[derive(Default)]
pub(super) struct Known {
    read: Mutex<Option<(String, Arc<Vec<Pinned>>)>>,
    /// One reading at a time, so a change is reported once.
    reading: tokio::sync::Mutex<()>,
}

impl Gate {
    fn rules_file(&self) -> PathBuf {
        self.0.dir.join("rules.toml")
    }

    fn rules_text(&self) -> Result<String> {
        match std::fs::read_to_string(self.rules_file()) {
            Ok(text) => Ok(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(_) => Err(GateError::RulesUnusable("the file cannot be read".into())),
        }
    }

    /// The rules now in force. An action that cannot learn them must not
    /// happen: an older copy could be looser than what the person just wrote.
    pub(super) async fn rules(&self) -> Result<Arc<Vec<Pinned>>> {
        let _reading = self.0.rules.reading.lock().await;
        let text = match self.rules_text() {
            Ok(text) => text,
            Err(error) => {
                self.report_rules("unreadable", &Err(error.clone()))?;
                return Err(error);
            }
        };
        let version = self.rules_version(&text)?;
        if let Some(known) = self.known_rules(&version) {
            return Ok(known);
        }
        let found = self.pin_rules(&text).await;
        if matches!(found, Err(GateError::ServiceUnreachable)) {
            return Err(GateError::ServiceUnreachable);
        }
        self.report_rules(&hash(&text), &found)?;
        let found = Arc::new(found?.into_iter().map(|(pinned, _)| pinned).collect());
        *self
            .0
            .rules
            .read
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((version, Arc::clone(&found)));
        // What the rules decide about may have waited for them.
        self.0.arrived.send_replace(());
        Ok(found)
    }

    /// The rules, or nothing while they cannot be used.
    pub(super) async fn usable_rules(&self) -> Result<Option<Arc<Vec<Pinned>>>> {
        match self.rules().await {
            Ok(rules) => Ok(Some(rules)),
            Err(GateError::RulesUnusable(_) | GateError::ServiceUnreachable) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The rules where they are known without asking a service.
    pub(super) fn rules_at_hand(&self) -> Option<Arc<Vec<Pinned>>> {
        self.known_rules(&self.rules_version(&self.rules_text().ok()?).ok()?)
    }

    fn known_rules(&self, version: &str) -> Option<Arc<Vec<Pinned>>> {
        self.0
            .rules
            .read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(known, _)| known == version)
            .map(|(_, rules)| Arc::clone(rules))
    }

    /// Names the text together with the accounts its names are looked up in.
    fn rules_version(&self, text: &str) -> Result<String> {
        let mut version = hash(text);
        for (connection, _) in self.connections() {
            version += &connection;
        }
        for account in self.resting()? {
            version += &account.connection;
        }
        Ok(version)
    }

    /// Finds the service's identity for every name, once per name.
    async fn pin_rules(&self, text: &str) -> Result<Vec<(Pinned, usize)>> {
        let resting = self.resting()?;
        let mut found = Vec::new();
        let mut used = Vec::new();
        for (at, rule) in rules::parse(text)?.into_iter().enumerate() {
            let wrong = |why: &str| GateError::RulesUnusable(format!("rule {}: {why}", at + 1));
            // A rule for an account that rests holds again with it, and is no
            // mistake meanwhile. It counts here with what is known of it.
            let resting: Vec<&str> = resting
                .iter()
                .filter(|one| rule.account == "*" || rule.account == one.name)
                .map(|one| one.connection.as_str())
                .collect();
            let accounts: Vec<(String, Arc<dyn Service>)> = match rule.account.as_str() {
                "*" => self.connections(),
                _ if !resting.is_empty() => Vec::new(),
                name => {
                    let live = self
                        .live(name)
                        .map_err(|_| wrong("no account has this name"))?;
                    vec![(live.connection, live.service)]
                }
            };
            let known = rule.action == "*"
                || accounts.is_empty()
                || !resting.is_empty()
                || accounts.iter().any(|(_, service)| {
                    service
                        .actions()
                        .iter()
                        .any(|(action, _)| *action == rule.action)
                });
            if !known {
                return Err(wrong("the account has no action of this name"));
            }
            let mut targets = Vec::new();
            for name in &rule.to {
                let mut somewhere = false;
                for connection in &resting {
                    let pinned = self.0.store.read(|session| session.pin(connection, name))?;
                    if let Some(id) = pinned {
                        used.push(((*connection).into(), name.clone()));
                        targets.push(id);
                        somewhere = true;
                    }
                }
                for (connection, service) in &accounts {
                    let pinned = self.0.store.read(|session| session.pin(connection, name))?;
                    let id = match pinned {
                        Some(id) => id,
                        None => match service.target(name).await {
                            Ok(target) => target.id,
                            Err(GateError::UnknownTarget) => continue,
                            Err(error) => return Err(error),
                        },
                    };
                    self.0
                        .store
                        .write(|session| session.set_pin(connection, name, &id))?;
                    used.push((connection.clone(), name.clone()));
                    targets.push(id);
                    somewhere = true;
                }
                if !somewhere {
                    // Passing over a `never` in silence would leave the
                    // person believing that it holds.
                    return Err(wrong("the service knows no target of this name"));
                }
            }
            found.push((Pinned { rule, targets }, at));
        }
        self.0.store.write(|session| session.keep_pins(&used))?;
        Ok(found)
    }

    /// Records changed rules and tells the person, also when Gate did not run
    /// while they were changed.
    fn report_rules(&self, version: &str, found: &Result<Vec<(Pinned, usize)>>) -> Result<()> {
        let (mark, event, entry, text) = match found {
            Ok(rules) => {
                let lines: Vec<String> = rules.iter().map(|(one, _)| one.rule.describe()).collect();
                let shown = match lines.is_empty() {
                    true => "There are none now.".into(),
                    false => format!("Now in force:\n- {}", lines.join("\n- ")),
                };
                (
                    version.to_owned(),
                    "rules_changed",
                    json!({ "rules": lines }),
                    format!("The rules of Gate were changed. {shown}"),
                )
            }
            Err(error) => (
                format!("{version} {error}"),
                "rules_unusable",
                json!({ "why": error.to_string() }),
                format!("I do nothing until this is mended: {error}."),
            ),
        };
        let now = self.now();
        let news = self.0.store.write(|session| {
            let before = session.settled("rules")?;
            if before.as_deref() == Some(&mark) {
                return Ok(false);
            }
            session.settle("rules", &mark)?;
            // No file on the first start is not a change.
            if before.is_none() && matches!(found, Ok(rules) if rules.is_empty()) {
                return Ok(false);
            }
            session.record(now, event, None, &entry)?;
            session.notify(None, &text, None, &random())?;
            Ok(true)
        })?;
        if news {
            self.0.posts.notify_one();
        }
        Ok(())
    }

    /// The sentences the person wrote for the model that judges requests.
    pub(super) fn policy(&self) -> Result<String> {
        let text = match std::fs::read_to_string(self.0.dir.join("policy.md")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return Err(GateError::Configuration("policy.md cannot be read")),
        };
        let mark = hash(&text);
        let now = self.now();
        let news = self.0.store.write(|session| {
            let before = session.settled("policy")?;
            if before.as_ref() == Some(&mark) {
                return Ok(false);
            }
            session.settle("policy", &mark)?;
            // No file on the first start is not a change.
            if before.is_none() && text.is_empty() {
                return Ok(false);
            }
            session.record(now, "policy_changed", None, &json!({}))?;
            let told =
                "The policy of Gate was changed. It says what may happen without asking you.";
            session.notify(None, told, None, &random())?;
            Ok(true)
        })?;
        if news {
            self.0.posts.notify_one();
        }
        Ok(text)
    }

    pub(super) fn show_policy(&self) -> Result<Value> {
        Ok(json!({ "policy": self.policy()? }))
    }

    /// The strictest rule that matches an action now.
    pub(super) fn judge(
        &self,
        session: &crate::store::Session,
        rules: &[Pinned],
        action: &Matched,
        now: Timestamp,
    ) -> Result<Option<Rule>> {
        // The names in the rules stand for what they mean at the account that
        // is connected now, so they say nothing about one it replaced.
        let account = session.account(action.account)?;
        if account.connection != action.connection {
            return Err(GateError::UnknownAccount);
        }
        let found = rules::judge(
            rules,
            action.account,
            action.action,
            action.target,
            now.to_zoned_datetime(TimeZone::system()).date(),
            |pinned| {
                let sent = session.allowed_since(
                    action.connection,
                    action.action,
                    &pinned.targets,
                    now - SignedDuration::from_hours(24),
                )?;
                Ok(sent >= pinned.rule.per_day.map_or(0, |most| most as usize))
            },
        )?;
        Ok(found.map(|pinned| pinned.rule.clone()))
    }

    pub(super) async fn show_rules(&self) -> Result<Value> {
        let rules = self.rules().await?;
        let rules: Vec<Value> = rules
            .iter()
            .enumerate()
            .map(|(at, one)| json!({ "number": at + 1, "rule": one.rule.describe() }))
            .collect();
        Ok(json!({ "rules": rules, "file": self.rules_file().to_string_lossy() }))
    }

    /// Adds a rule to the file, unless the file would be worse for it.
    pub(super) async fn add_rule(&self, decision: &str, asked: &Asked) -> Result<Value> {
        let mut table = toml_edit::Table::new();
        table["account"] = toml_edit::value(asked.need("account")?);
        table["action"] = toml_edit::value(asked.need("action")?);
        let to: toml_edit::Array = asked.texts("to").into_iter().collect();
        if !to.is_empty() {
            table["to"] = toml_edit::value(to);
        }
        table["decision"] = toml_edit::value(decision);
        if let Some(most) = asked.number("per_day") {
            table["per_day"] = toml_edit::value(super::number(most));
        }
        if let Some(day) = asked.text("until") {
            let day = day
                .parse::<toml_edit::Datetime>()
                .map_err(|_| GateError::malformed("until must be a day, such as 2027-03-31"))?;
            table["until"] = toml_edit::value(day);
        }
        self.change_rules(|rules| {
            rules.push(table);
            Ok(())
        })
        .await
    }

    pub(super) async fn drop_rule(&self, asked: &Asked) -> Result<Value> {
        let at = usize::try_from(asked.number("rule").unwrap_or(0)).unwrap_or(0);
        self.change_rules(|rules| {
            if at == 0 || at > rules.len() {
                return Err(GateError::UnknownRule);
            }
            rules.remove(at - 1);
            Ok(())
        })
        .await
    }

    async fn change_rules(
        &self,
        change: impl FnOnce(&mut toml_edit::ArrayOfTables) -> Result<()>,
    ) -> Result<Value> {
        let _changing = self.0.changing.lock().await;
        let text = self.rules_text()?;
        rules::parse(&text)?;
        let unusable = || GateError::RulesUnusable("the file is not understood".into());
        let mut document: toml_edit::DocumentMut = text.parse().map_err(|_| unusable())?;
        let rules = document
            .entry("rule")
            .or_insert(toml_edit::Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .ok_or_else(unusable)?;
        change(rules)?;
        let mut changed = document.to_string();
        if text.is_empty() {
            changed.insert_str(0, HEADING);
        }
        // Names are looked up before the file changes, so a mistyped one
        // stops nothing but this command.
        rules::parse(&changed).map_err(as_malformed)?;
        self.pin_rules(&changed).await.map_err(as_malformed)?;
        akasha_gate_vault::root::replace(&self.rules_file(), changed.as_bytes())?;
        self.show_rules().await
    }
}

/// What a rule is matched against.
pub(super) struct Matched<'a> {
    pub connection: &'a str,
    pub account: &'a str,
    pub action: &'a str,
    pub target: &'a Target,
}

fn as_malformed(error: GateError) -> GateError {
    match error {
        GateError::RulesUnusable(why) => GateError::Malformed(why),
        error => error,
    }
}

pub(super) fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
