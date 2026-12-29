//! What is done on GitHub, in the person's name.

use super::reading::check_repo;
use super::{Hub, PAGE, Repo, closing_of, id_of, is_pull, parts, string, time, version_at};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input::Fields;
use akasha_gate_connector::polling::state_without;
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Facts, Plan, Reference, Reworded, Sent, Target};
use akasha_gate_connector::twins::{Twin, Twins, same_text};
use akasha_gate_connector::wording::{check_length, fingerprint};
use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};

impl Hub {
    pub(super) async fn plan_doing(&self, action: &str, input: &Value) -> Result<Plan> {
        let known: &[&str] = match action {
            "issue.create" => &["in", "title", "text", "labels", "assignees"],
            "issue.update" => &["in", "number", "title", "text"],
            "issue.close" => &["in", "number", "reason"],
            "issue.reopen" => &["in", "number"],
            "comment.post" => &["in", "number", "text"],
            "labels.add" => &["in", "number", "labels"],
            "labels.remove" => &["in", "number", "label"],
            _ => &["in", "number", "assignees"],
        };
        let fields = Fields::of(input, known)?;
        let name = fields.need("in")?;
        parts(name)?;
        let repo = self.repo(name).await?;
        check_repo(&repo.target)?;
        for field in ["title", "text"] {
            check_length(fields.get(field).unwrap_or_default())?;
        }
        let mut payload = json!({ "action": action });
        let mut notifies = Vec::new();
        for field in ["title", "text"] {
            if let Some(text) = fields.get(field) {
                payload[field] = text.into();
                notifies.extend(mentioned(text));
            }
        }
        let labels = fields.names("labels");
        let assignees = fields.names("assignees");
        self.check_people_and_labels(&repo, &labels, &assignees)
            .await?;
        let (summary, shows) = if action == "issue.create" {
            fields.need("title")?;
            payload["labels"] = json!(labels);
            payload["assignees"] = json!(assignees);
            ("Open an issue in your name".to_owned(), whole(&payload))
        } else {
            fields.need("number")?;
            let number = fields.number("number", 1)?.to_string();
            let issue = self.issue(&repo.target.name, &number).await?;
            payload["number"] = number.into();
            payload["item"] = id_of(&issue).into();
            let what = match action {
                "comment.post" => "Comment on",
                "issue.close" => "Close",
                "issue.reopen" => "Open again",
                "labels.add" => "Add labels to",
                "labels.remove" => "Take a label from",
                "assignees.add" => "Assign",
                "assignees.remove" => "Take assignees from",
                _ => "Change",
            };
            let link = string(&issue["html_url"]);
            let shows = self.fill(action, &fields, &issue, &mut payload)?;
            (format!("{what} {link} in your name"), shows)
        };
        if action != "assignees.remove" {
            notifies.extend(assignees.iter().map(|login| format!("@{login}")));
        }
        notifies.sort();
        notifies.dedup();
        Ok(Plan {
            action: action.into(),
            reach: self.look_up_reach(&repo).await?,
            facts: Facts {
                only_reads: false,
                // Watchers, apps and hooks learn of it, which GitHub does not
                // tell.
                reaches_others: Some(true),
                can_be_undone: Some(false),
            },
            summary,
            notifies,
            shows,
            payload,
            editable: action == "comment.post",
            target: repo.target,
            thread: None,
        })
    }

    /// Puts into the payload what is done to an issue there is, and says it.
    fn fill(
        &self,
        action: &str,
        fields: &Fields<'_>,
        issue: &Value,
        payload: &mut Value,
    ) -> Result<String> {
        let has = |list: &str, key: &str, name: &str| {
            let list = issue[list].as_array().into_iter().flatten();
            list.into_iter()
                .any(|one| string(&one[key]).eq_ignore_ascii_case(name))
        };
        let title = string(&issue["title"]);
        if action.starts_with("issue.") && is_pull(issue) {
            return Err(GateError::malformed(
                "this is a pull request, which Gate only comments on, labels and assigns",
            ));
        }
        let closed = issue["state"] == "closed";
        Ok(match action {
            "comment.post" => fields.need("text")?.into(),
            "issue.update" => {
                if fields.get("title").is_none() && fields.get("text").is_none() {
                    return Err(GateError::malformed("input needs `title` or `text`"));
                }
                payload["before"] = texts_of(issue).into();
                format!("Now: {title}\n\nIn its place:\n{}", whole(payload))
            }
            "issue.close" if closed => return Err(GateError::malformed("it is closed already")),
            "issue.reopen" if !closed => return Err(GateError::malformed("it is open already")),
            "issue.close" => {
                let reason = fields.choice("reason", &["completed", "not_planned"])?;
                payload["reason"] = reason.into();
                format!("{title}\n\nReason: {reason}")
            }
            "issue.reopen" => title,
            "labels.remove" => {
                let label = fields.need("label")?;
                if !has("labels", "name", label) {
                    return Err(GateError::malformed("the issue has no such label"));
                }
                payload["labels"] = json!([label]);
                format!("{title}\n\nLabel: {label}")
            }
            "labels.add" => {
                fields.need("labels")?;
                let mut labels = fields.names("labels");
                labels.retain(|label| !has("labels", "name", label));
                if labels.is_empty() {
                    return Err(GateError::malformed("the issue has these labels already"));
                }
                payload["labels"] = json!(labels);
                format!("{title}\n\nLabels: {}", labels.join(", "))
            }
            _ => {
                fields.need("assignees")?;
                let mut people = fields.names("assignees");
                let adds = action == "assignees.add";
                people.retain(|login| has("assignees", "login", login) != adds);
                if people.is_empty() {
                    return Err(GateError::malformed("nothing would change"));
                }
                payload["assignees"] = json!(people);
                format!("{title}\n\nAssignees: {}", people.join(", "))
            }
        })
    }

    /// GitHub leaves out without a word what the person may not set, and whom
    /// it does not know.
    async fn check_people_and_labels(
        &self,
        repo: &Repo,
        labels: &[String],
        assignees: &[String],
    ) -> Result<()> {
        if (!labels.is_empty() || !assignees.is_empty()) && !repo.push {
            return Err(GateError::refused("no_push_access"));
        }
        if assignees.len() > 10 {
            return Err(GateError::malformed("an issue has at most 10 assignees"));
        }
        let [owner, name] = parts(&repo.target.name)?;
        for (kind, names, why) in [
            ("labels", labels, "the repository has no such label"),
            (
                "assignees",
                assignees,
                "nobody of this name can be assigned",
            ),
        ] {
            for one in names {
                let path = ["repos", owner, name, kind, one.as_str()];
                match self.rest.get(&path, &[]).await {
                    Ok(_) => {}
                    Err(Trouble::Refused("not_found")) => return Err(GateError::malformed(why)),
                    Err(trouble) => return Err(trouble.into()),
                }
            }
        }
        Ok(())
    }

    pub(super) async fn carry_out(&self, target: &Target, payload: &Value, mark: &str) -> Sent {
        match self.try_to_carry_out(target, payload, mark).await {
            Ok(reference) => {
                self.twins.forget(mark);
                Sent::Done(reference)
            }
            Err(trouble) => trouble.into(),
        }
    }

    async fn try_to_carry_out(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
    ) -> Result<Reference, Trouble> {
        let [owner, name] = parts(&target.name).map_err(|_| Trouble::NeverLeft)?;
        let action = payload["action"].as_str().unwrap_or_default();
        if action == "issue.create" {
            let mut body = json!({ "title": payload["title"], "labels": payload["labels"],
                                   "assignees": payload["assignees"] });
            if payload["text"].is_string() {
                body["body"] = payload["text"].clone();
            }
            let path = ["repos", owner, name, "issues"];
            let twins = self.twins_of(target, payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
            let made = self.rest.send(Method::POST, &path, &body).await?.body;
            self.opened
                .has_added(&id_of(&made), time(&made["created_at"]));
            return reference(id_of(&made), &made);
        }
        let number = payload["number"].as_str().unwrap_or_default();
        let path = ["repos", owner, name, "issues", number];
        // Nothing has left yet, whatever comes of this.
        let (now, before) = match self.rest.get(&path, &[]).await {
            Ok(answer) => (answer.now(), answer.body),
            Err(Trouble::Refused(why)) => return Err(Trouble::Refused(why)),
            Err(_) => return Err(Trouble::NeverLeft),
        };
        if payload["item"] != id_of(&before) {
            return Err(Trouble::Refused("target_gone"));
        }
        if action == "issue.update" && payload["before"] != texts_of(&before) {
            return Err(Trouble::Refused("changed_meanwhile"));
        }
        let updated = time(&before["updated_at"]);
        let rest = apart_from(payload, &before);
        self.opened
            .is_about_to_act(&id_of(&before), updated, now, &rest)?;
        let is_all = |there: &Value| {
            let is_all = apart_from(payload, there) == rest
                && (action == "comment.post" || stands_as_wanted(action, payload, there));
            if !is_all {
                let updated = time(&there["updated_at"]).unwrap_or(now);
                self.opened.is_by_others(&id_of(&before), updated);
            }
            if let Some(updated) = time(&there["updated_at"]) {
                let state = state_without(there, VOLATILE);
                self.opened.has_left(&id_of(&before), updated, &state);
            }
            is_all
        };
        let below = |list| ["repos", owner, name, "issues", number, list];
        let send = async |method, path: &[&str], body| {
            let sent = self.rest.send(method, path, &body).await;
            self.opened.came_to(&id_of(&before), sent)
        };
        match action {
            "comment.post" => {
                let twins = self.twins_of(target, payload, Twins::since()).await;
                self.twins.note(mark, twins)?;
                let body = json!({ "body": payload["text"] });
                let made = send(Method::POST, &below("comments"), body).await?.body;
                self.opened
                    .has_added(&id_of(&before), time(&made["created_at"]));
                is_all(
                    &self
                        .rest
                        .get(&path, &[])
                        .await
                        .map_or(Value::Null, |one| one.body),
                );
                return reference(format!("comment:{}", made["id"]), &made);
            }
            "issue.update" => {
                let mut body = json!({});
                for (field, theirs) in [("title", "title"), ("text", "body")] {
                    if payload[field].is_string() {
                        body[theirs] = payload[field].clone();
                    }
                }
                send(Method::PATCH, &path, body).await?;
            }
            "issue.close" => {
                let body = json!({ "state": "closed", "state_reason": payload["reason"] });
                let closed = send(Method::PATCH, &path, body).await?.body;
                let updated = time(&closed["updated_at"]);
                self.opened.has_changed(&id_of(&before), updated);
                is_all(&closed);
                return reference(closing_of(&closed), &closed);
            }
            "issue.reopen" => {
                let body = json!({ "state": "open", "state_reason": "reopened" });
                send(Method::PATCH, &path, body).await?;
            }
            "labels.add" => {
                let body = json!({ "labels": payload["labels"] });
                send(Method::POST, &below("labels"), body).await?;
            }
            "labels.remove" => {
                let label = payload["labels"][0].as_str().unwrap_or_default();
                let path = ["repos", owner, name, "issues", number, "labels", label];
                send(Method::DELETE, &path, json!({})).await?;
            }
            "assignees.add" | "assignees.remove" => {
                let method = match action {
                    "assignees.add" => Method::POST,
                    _ => Method::DELETE,
                };
                let body = json!({ "assignees": payload["assignees"] });
                send(method, &below("assignees"), body).await?;
            }
            _ => return Err(Trouble::Refused("unknown_action")),
        }
        // It is done. What it came to is only needed to know it again.
        let after = match self.rest.get(&path, &[]).await {
            Ok(after) => after.body,
            Err(_) => Value::Null,
        };
        let updated = time(&after["updated_at"]);
        let is_all = is_all(&after);
        let moved = after["updated_at"] != before["updated_at"];
        self.opened.has_changed(&id_of(&before), updated);
        Ok(brought_to(
            &before,
            updated.filter(|_| is_all && moved),
            mark,
        ))
    }

    /// What the person has there of the kind that is sent, unless there is more
    /// than Gate looks through.
    async fn twins_of(
        &self,
        target: &Target,
        payload: &Value,
        since: Timestamp,
    ) -> Result<Option<Vec<Twin>>, Trouble> {
        let [owner, name] = parts(&target.name).map_err(|_| Trouble::Refused("strange_name"))?;
        let since = since.to_string();
        let creates = payload["action"] == "issue.create";
        let (found, more) = if creates {
            let query = [
                ("creator", self.profile.login.as_str()),
                ("state", "all"),
                ("since", &since),
                ("per_page", PAGE),
            ];
            let path = ["repos", owner, name, "issues"];
            self.list(&path, &query, 5).await?
        } else {
            let number = payload["number"].as_str().unwrap_or_default();
            let query = [("since", since.as_str()), ("per_page", PAGE)];
            let path = ["repos", owner, name, "issues", number, "comments"];
            self.list(&path, &query, 10).await?
        };
        if more {
            return Ok(None);
        }
        let is_same = |one: &Value| {
            same_text(&one["body"], &payload["text"])
                && (!creates || same_text(&one["title"], &payload["title"]))
        };
        let twin = |one: &Value| {
            let id = match creates {
                true => id_of(one),
                false => format!("comment:{}", one["id"]),
            };
            Some(Twin {
                reference: reference(id, one).ok()?,
                same: is_same(one),
                at: time(&one["created_at"])?,
            })
        };
        let twins = found
            .iter()
            .filter(|one| self.is_person(&one["user"]))
            .filter_map(twin);
        Ok(Some(twins.collect()))
    }

    /// Looks whether something whose answer was lost was done after all.
    pub(super) async fn find_done(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
        taken: &[String],
        since: Timestamp,
    ) -> Result<Option<Reference>> {
        let action = payload["action"].as_str().unwrap_or_default();
        if ["issue.create", "comment.post"].contains(&action) {
            let since = self.rest.get(&["user"], &[]).await?.at_the_service(since);
            let twins = self.twins_of(target, payload, since).await?;
            return Ok(self.twins.sent(mark, twins, taken, since));
        }
        let number = payload["number"].as_str().unwrap_or_default();
        // When it was asked for, the issue stood another way. Now it stands
        // as wanted, and it hardly matters who saw to that.
        let issue = self.issue(&target.name, number).await?;
        if !stands_as_wanted(action, payload, &issue) {
            return Ok(None);
        }
        Ok(Some(match action {
            "issue.close" => Reference {
                id: closing_of(&issue),
                link: link_of(&issue),
            },
            _ => {
                let rest = apart_from(payload, &issue);
                // Somebody else can have changed it since.
                let is_all = self.opened.is_all_gate_did(&id_of(&issue), &rest);
                let updated = time(&issue["updated_at"]).filter(|_| is_all);
                if is_all {
                    self.opened.has_changed(&id_of(&issue), updated);
                }
                brought_to(&issue, updated, mark)
            }
        }))
    }
}

const VOLATILE: &[&str] = &["updated_at", "comments"];

/// The state of all in an issue that this does not change. What is said below
/// it arrives by itself.
fn apart_from(payload: &Value, issue: &Value) -> String {
    let changed: &[&str] = match payload["action"].as_str().unwrap_or_default() {
        "issue.close" | "issue.reopen" => &["state", "state_reason", "closed_at", "closed_by"],
        // The first of the assignees.
        "assignees.add" | "assignees.remove" => &["assignee"],
        _ => &[],
    };
    let mut fields = [VOLATILE, changed].concat();
    for (sent, field) in [("title", "title"), ("text", "body")] {
        if payload["action"] == "issue.update" && !payload[sent].is_null() {
            fields.push(field);
        }
    }
    let mut issue = issue.clone();
    for (list, key) in [("labels", "name"), ("assignees", "login")] {
        let names = payload[list].as_array().into_iter().flatten();
        let names: Vec<&str> = names.filter_map(Value::as_str).collect();
        if let Some(there) = issue[list].as_array_mut() {
            there.retain(|one| {
                let name = one[key].as_str().unwrap_or_default();
                !names.iter().any(|sent| sent.eq_ignore_ascii_case(name))
            });
        }
    }
    state_without(&issue, &fields)
}

fn stands_as_wanted(action: &str, payload: &Value, issue: &Value) -> bool {
    let all = |field: &str, key: &str, there: bool| {
        let wanted = payload[field].as_array().into_iter().flatten();
        wanted.into_iter().all(|name| {
            let list = issue[field].as_array().into_iter().flatten();
            let name = name.as_str().unwrap_or_default();
            there
                == list
                    .into_iter()
                    .any(|one| string(&one[key]).eq_ignore_ascii_case(name))
        })
    };
    match action {
        "issue.update" => {
            (payload["title"].is_null() || same_text(&payload["title"], &issue["title"]))
                && (payload["text"].is_null() || same_text(&payload["text"], &issue["body"]))
        }
        "issue.close" => issue["state"] == "closed",
        "issue.reopen" => issue["state"] == "open",
        "labels.add" => all("labels", "name", true),
        "labels.remove" => all("labels", "name", false),
        "assignees.add" => all("assignees", "login", true),
        "assignees.remove" => all("assignees", "login", false),
        _ => false,
    }
}

pub(super) fn reword(payload: &Value, text: &str) -> Result<Reworded> {
    check_length(text)?;
    let mut payload = payload.clone();
    payload["text"] = text.into();
    let mut notifies = mentioned(text);
    notifies.sort();
    notifies.dedup();
    Ok(Reworded {
        notifies,
        shows: text.into(),
        payload,
    })
}

/// The state an issue was brought to at that time. Without one the change that
/// is seen there is not only Gate's, and is not claimed.
fn brought_to(issue: &Value, updated: Option<Timestamp>, mark: &str) -> Reference {
    Reference {
        id: match updated {
            Some(_) => version_at(&id_of(issue), updated),
            None => format!("{}:{mark}", id_of(issue)),
        },
        link: link_of(issue),
    }
}

fn link_of(thing: &Value) -> Option<String> {
    thing["html_url"].as_str().map(Into::into)
}

/// An answer without an identity says nothing certain.
fn reference(id: String, thing: &Value) -> Result<Reference, Trouble> {
    match thing["id"].is_number() {
        true => Ok(Reference {
            id,
            link: link_of(thing),
        }),
        false => Err(Trouble::Unclear),
    }
}

/// The parts of a payload for the person to read.
fn whole(payload: &Value) -> String {
    let mut parts = Vec::new();
    for field in ["title", "text"] {
        parts.extend(payload[field].as_str().map(str::to_owned));
    }
    for (field, name) in [("labels", "Labels"), ("assignees", "Assignees")] {
        let names = payload[field].as_array().into_iter().flatten();
        let names: Vec<&str> = names.filter_map(Value::as_str).collect();
        if !names.is_empty() {
            parts.push(format!("{name}: {}", names.join(", ")));
        }
    }
    parts.join("\n\n")
}

/// Tells whether the texts of an issue are still those the person saw.
fn texts_of(issue: &Value) -> String {
    fingerprint(&[&issue["title"], &issue["body"]])
}

/// Whom a text calls. One too many is named rather than one too few.
fn mentioned(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('@') {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|before| before.is_ascii_alphanumeric()) {
            continue;
        }
        let name: String = text[at + 1..]
            .chars()
            .take_while(|letter| letter.is_ascii_alphanumeric() || "-_/".contains(*letter))
            .collect();
        if !name.is_empty() {
            found.push(format!("@{name}"));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_is_told_from_an_address() {
        let found = mentioned("@mika and @acme/printers, not rin@press.example (@jun)");
        assert_eq!(found, ["@mika", "@acme/printers", "@jun"]);
    }
}
