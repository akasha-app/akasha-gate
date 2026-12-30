//! Calling the tools of GitHub's MCP server, in the person's name.

use super::tools::{self, Makes, Meaning, Place, WORDS};
use super::{Hub, PAGE, Repo, boards, closing_of, id_of, parts, string, time, version_at};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::polling::state_without;
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Facts, Plan, Reference, Sent, Target, Tool, Who};
use akasha_gate_connector::twins::{Twin, Twins, same_text};
use akasha_gate_connector::wording::{check_length, fingerprint};
use akasha_gate_connector_mcp::{Answer, Line};
use jiff::Timestamp;
use serde_json::{Map, Value, json};

pub(super) type Arguments = Map<String, Value>;

/// What a call changes in an issue, as REST shows it.
const VOLATILE: &[&str] = &["updated_at", "comments"];
const STATE: &[&str] = &["state", "state_reason", "closed_at", "closed_by"];
/// The arguments that stand in the place of what is there.
const REPLACED: &[&str] = &["title", "body", "labels", "assignees", "milestone", "type"];

impl Hub {
    pub(super) async fn plan_call(&self, name: &str, input: &Value) -> Result<Plan> {
        self.check_may(name).await?;
        let mut known = self.known_tools().into_iter();
        let tool = known
            .find(|tool| tool.name == name)
            .ok_or(GateError::UnknownAction)?;
        let given = input
            .as_object()
            .ok_or_else(|| GateError::malformed("arguments must be an object"))?;
        tools::check(&tool, given)?;
        let meaning = tools::meaning(&tool, given);
        if meaning.is_some() && !tools::needs(name).is_empty() {
            boards::check(given)?;
        }
        match meaning {
            None => {
                let payload = payload_of(&tool, given);
                Ok(Plan::unknown(name, tools::shown(given), payload))
            }
            Some(meaning) if meaning.reads => self.plan_reading(&tool, given, &meaning).await,
            Some(meaning) if meaning.place == Place::Board => {
                self.plan_on_board(&tool, given, &meaning).await
            }
            Some(meaning) => self.plan_doing(&tool, given, &meaning).await,
        }
    }

    async fn plan_reading(
        &self,
        tool: &Tool,
        given: &Arguments,
        meaning: &Meaning,
    ) -> Result<Plan> {
        let target = match self.place(given, meaning).await? {
            (Some(target), _) => target,
            (None, _) => Target {
                name: "GitHub".into(),
                ..Target::default()
            },
        };
        let mut recorded = given.clone();
        recorded.retain(|name, _| !WORDS.contains(&name.as_str()));
        Ok(Plan {
            knows_tool: true,
            action: tool.name.clone(),
            target: Some(target),
            reach: None,
            facts: facts(meaning),
            summary: meaning.what.into(),
            notifies: Some(Vec::new()),
            // The whole of it, which the payload must not hold.
            shows: Value::from(given.clone()).to_string(),
            payload: payload_of(tool, &recorded),
            text_at: None,
        })
    }

    async fn plan_doing(&self, tool: &Tool, given: &Arguments, meaning: &Meaning) -> Result<Plan> {
        let name = tool.name.as_str();
        let mut payload = payload_of(tool, given);
        for field in ["title", "body"] {
            check_length(text(given, field))?;
        }
        let (target, repo) = self.place(given, meaning).await?;
        if let Some(repo) = repo.as_ref().filter(|_| name == "issue_write") {
            let (labels, assignees) = (names(given, "labels"), names(given, "assignees"));
            self.check_people_and_labels(repo, &labels, &assignees)
                .await?;
        }
        if let Some(repo) = &repo {
            check_teams(repo, &names(given, "reviewers"))?;
        }
        let mut what = meaning.what.to_owned();
        let mut shows = tools::shown(given);
        if let Some(repo) = repo.as_ref().map(|repo| repo.target.name.as_str()) {
            let number = match name {
                "update_issue_comment" => {
                    let comment = self.comment(repo, given).await?;
                    payload["before"] = fingerprint(&[&comment["body"]]).into();
                    let address = comment["issue_url"].as_str();
                    address.and_then(|one| Some(one.rsplit('/').next()?.to_owned()))
                }
                _ => match meaning.item {
                    Some(field) => Some(number(given, field)?),
                    None => None,
                },
            };
            what = match number {
                Some(number) => {
                    let issue = self.issue(repo, &number).await?;
                    payload["number"] = number.into();
                    payload["item"] = id_of(&issue).into();
                    let replaced = replaced(name, given);
                    if !replaced.is_empty() {
                        payload["before"] = state_of(&issue, &replaced).into();
                    }
                    shows = format!("Now called: {}\n\n{shows}", string(&issue["title"]));
                    format!("{what} {}", string(&issue["html_url"]))
                }
                None => format!("{what} in {repo}"),
            };
        }
        Ok(Plan {
            knows_tool: true,
            action: name.into(),
            reach: match &repo {
                Some(repo) => self.look_up_reach(repo).await?,
                None => None,
            },
            facts: facts(meaning),
            summary: format!("{what} in your name"),
            notifies: meaning.notifies.map(|(texts, people)| {
                let texts = texts.iter().flat_map(|field| mentioned(text(given, field)));
                let people = people.iter().flat_map(|field| names(given, field));
                let mut all: Vec<Who> = texts.chain(people.map(|name| called(&name))).collect();
                all.sort();
                all.dedup();
                all
            }),
            shows,
            payload,
            text_at: (!text(given, "body").is_empty()).then(|| "/body".into()),
            target,
        })
    }

    /// The target of a call, and the repository where it is one.
    async fn place(
        &self,
        given: &Arguments,
        meaning: &Meaning,
    ) -> Result<(Option<Target>, Option<Repo>)> {
        let name = format!("{}/{}", text(given, "owner"), text(given, "repo"));
        let owner = match meaning.place {
            Place::Repo => {
                let repo = self.repo(&name).await?;
                return Ok((Some(repo.target.clone()), Some(repo)));
            }
            Place::Board => {
                let number = number(given, "project_number")?;
                let board = self.board(text(given, "owner"), &number).await?;
                return Ok((Some(board.target), None));
            }
            Place::Owner(field) => text(given, field),
            Place::OwnerOrPerson(field) => match text(given, field) {
                "" => self.profile.login.as_str(),
                owner => owner,
            },
            // An address made of them must not say anything else.
            Place::Unknown => return parts(&name).map(|_| (None, None)),
            Place::Everywhere => return Ok((None, None)),
        };
        parts(&format!("{owner}/x"))?;
        Ok((Some(self.find_target(owner).await?), None))
    }

    async fn comment(&self, repo: &str, given: &Arguments) -> Result<Value> {
        let [owner, name] = parts(repo)?;
        let comment = number(given, "comment_id")?;
        let path = ["repos", owner, name, "issues", "comments", &comment];
        let found = self.access.get(&path, &[]).await;
        Ok(found.map_err(super::or_unknown)?.body)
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
                match self.access.get(&path, &[]).await {
                    Ok(_) => {}
                    Err(Trouble::Refused("not_found")) => return Err(GateError::malformed(why)),
                    Err(trouble) => return Err(trouble.into()),
                }
            }
        }
        Ok(())
    }

    /// Opens a line for this call, if the tool is still what it was when
    /// whoever judges it was asked.
    async fn line_for(&self, payload: &Value) -> Result<(Line, Tool), Trouble> {
        let (line, tools) = self.open_line().await.map_err(|trouble| match trouble {
            // The call itself has not left.
            Trouble::Unclear => Trouble::NeverLeft,
            trouble => trouble,
        })?;
        let mut tools = tools.into_iter();
        let tool = tools
            .find(|tool| payload["tool"] == tool.name)
            .ok_or(Trouble::Refused("tool_gone"))?;
        match payload["schema"] == shape(&tool) {
            true => Ok((line, tool)),
            false => Err(Trouble::Refused("tool_changed")),
        }
    }

    /// Calls a tool on this line. It can be older than a token that was renewed
    /// since, and then the server took nothing yet.
    async fn call_on(
        &self,
        line: Line,
        tool: &str,
        given: Arguments,
        payload: &Value,
    ) -> Result<Answer, Trouble> {
        match line.call(tool, given.clone()).await {
            Err(Trouble::Refused("unauthorized")) if self.access.renews() => {
                let (line, _) = self.line_for(payload).await?;
                line.call(tool, given).await
            }
            came => came,
        }
    }

    pub(super) async fn carry_out_reading(&self, plan: &Plan) -> Result<Value> {
        let given = serde_json::from_str(&plan.shows)
            .map_err(|_| GateError::Storage("unreadable call".into()))?;
        let (line, _) = self.line_for(&plan.payload).await?;
        let answer = self
            .call_on(line, &plan.action, given, &plan.payload)
            .await?;
        Ok(match answer.is_error {
            true => json!({ "is_error": true, "answer": answer.content }),
            false => json!({ "answer": answer.content }),
        })
    }

    pub(super) async fn carry_out(&self, target: &Target, payload: &Value, mark: &str) -> Sent {
        let came = self.try_to_carry_out(target, payload, mark).await;
        if !matches!(came, Err(Trouble::Unclear)) {
            self.twins.forget(mark);
        }
        match came {
            Ok((reference, answer)) => Sent::Answered {
                reference,
                answer: json!({ "answer": answer }),
            },
            Err(trouble) => trouble.into(),
        }
    }

    async fn try_to_carry_out(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
    ) -> Result<(Option<Reference>, Value), Trouble> {
        let (line, tool) = self.line_for(payload).await?;
        let given = payload["arguments"].as_object().cloned();
        let given = given.unwrap_or_default();
        let meaning = tools::meaning(&tool, &given);
        let is_on_boards = !tools::needs(&tool.name).is_empty();
        let send = async || {
            let answer = self
                .call_on(line, &tool.name, given.clone(), payload)
                .await?;
            match answer.is_error {
                // Some of several changes may have been made or not.
                false if is_on_boards && answer.content["unknown"].as_u64() > Some(0) => {
                    Err(Trouble::Unclear)
                }
                false => Ok(answer.content),
                true => {
                    let is_one = meaning.as_ref().is_some_and(|one| one.is_one_request);
                    let of_boards = boards::refusal(&answer.content).filter(|_| is_on_boards);
                    Err(match of_boards {
                        Some(refusal) => refusal,
                        None if is_one => refusal(&answer.content),
                        None => Trouble::Unclear,
                    })
                }
            }
        };
        if is_on_boards {
            let _changing = self.followed.changing.lock().await;
            let before = self.check_items(payload).await?;
            let adds = text(&given, "method") == "add_project_item";
            let was_there = adds && self.is_on(&target.id, payload).await?;
            let done = self.is_about_to_change(payload, &before, mark).await?;
            let came = send().await;
            if !matches!(came, Ok(_) | Err(Trouble::Unclear)) {
                self.followed.did_nothing(&target.id, mark);
            }
            let answer = came?;
            // It does not say of which item that is so.
            if answer["failed"].as_u64().unwrap_or_default() == 0 {
                self.followed.did_it(&target.id, mark);
            }
            let made = self.made_on_board(&given, payload, &answer).await;
            let made = made.filter(|_| !was_there);
            if let Some(made) = made.as_ref().filter(|_| adds) {
                self.followed.has_added(&target.id, &made.id, mark);
            }
            return Ok((made.or(done), answer));
        }
        let Some(meaning) = meaning.as_ref().filter(|one| one.place == Place::Repo) else {
            return Ok((None, send().await?));
        };
        let repo = target.name.as_str();
        if meaning.makes == Makes::Issue {
            let twins = self.twins_of(target, payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
        }
        let Some(number) = payload["number"].as_str() else {
            let answer = send().await?;
            let reference = self.made(repo, meaning.makes, &answer).await?;
            return Ok((reference, answer));
        };
        let [owner, name] = parts(repo).map_err(|_| Trouble::NeverLeft)?;
        let path = ["repos", owner, name, "issues", number];
        // Nothing has left yet, whatever comes of this.
        let (now, before) = match self.access.get(&path, &[]).await {
            Ok(answer) => (answer.now(), answer.body),
            Err(Trouble::Refused(why)) => return Err(Trouble::Refused(why)),
            Err(_) => return Err(Trouble::NeverLeft),
        };
        let item = id_of(&before);
        if payload["item"] != item {
            return Err(Trouble::Refused("target_gone"));
        }
        let there = match tool.name.as_str() {
            "update_issue_comment" => match self.comment(repo, &given).await {
                Ok(comment) => fingerprint(&[&comment["body"]]),
                Err(GateError::UnknownTarget) => return Err(Trouble::Refused("target_gone")),
                Err(_) => return Err(Trouble::NeverLeft),
            },
            name => state_of(&before, &replaced(name, &given)),
        };
        if payload["before"].is_string() && payload["before"] != there {
            return Err(Trouble::Refused("changed_meanwhile"));
        }
        if meaning.makes == Makes::Comment {
            let twins = self.twins_of(target, payload, Twins::since()).await;
            self.twins.note(mark, twins)?;
        }
        let untouched = apart_from(&tool.name, &given, &before);
        let updated = time(&before["updated_at"]);
        self.opened.is_about_to_act(&item, updated, now)?;
        let answer = self.opened.came_to(&item, send().await)?;
        let made = match meaning.makes {
            Makes::Nothing => None,
            makes => {
                let made = made_in(&answer).ok_or(Trouble::Unclear)?;
                let (kind, list) = match makes {
                    Makes::CodeComment => ("code_comment", "pulls"),
                    _ => ("comment", "issues"),
                };
                let path = ["repos", owner, name, list, "comments", &made.id];
                let shown = self.access.get(&path, &[]).await;
                let created = shown.map_or(Value::Null, |one| one.body["created_at"].clone());
                self.opened.has_added(&item, time(&created));
                Some(Reference {
                    id: format!("{kind}:{}", made.id),
                    ..made
                })
            }
        };
        // It is done. What it came to is only needed to know it again.
        let after = self.access.get(&path, &[]).await;
        let after = after.map_or(Value::Null, |one| one.body);
        let updated = time(&after["updated_at"]);
        let is_all = apart_from(&tool.name, &given, &after) == untouched
            && stands_as_wanted(&tool.name, &given, &after);
        if !is_all {
            self.opened.is_by_others(&item, updated.unwrap_or(now));
        }
        if let Some(updated) = updated {
            let state = state_without(&after, VOLATILE);
            self.opened.has_left(&item, updated, &state);
        }
        if made.is_some() {
            return Ok((made, answer));
        }
        self.opened.has_changed(&item, updated);
        let is_closed = closes(&tool.name, &given)
            && before["state"] == "open"
            && after["state"] == "closed"
            && self.is_person(&after["closed_by"]);
        let moved = after["updated_at"] != before["updated_at"];
        let id = match updated.filter(|_| is_all && moved) {
            _ if is_closed => closing_of(&after),
            Some(updated) => version_at(&item, Some(updated)),
            // Not only Gate's, so that it is not claimed.
            None => format!("{item}:{mark}"),
        };
        let link = before["html_url"].as_str().map(Into::into);
        Ok((Some(Reference { id, link }), answer))
    }

    /// Names what was made as the news name it.
    async fn made(
        &self,
        repo: &str,
        makes: Makes,
        answer: &Value,
    ) -> Result<Option<Reference>, Trouble> {
        if makes == Makes::Nothing {
            return Ok(None);
        }
        let made = made_in(answer).ok_or(Trouble::Unclear)?;
        let number = made.link.as_deref().and_then(|one| one.rsplit('/').next());
        let shown = self.issue(repo, number.unwrap_or_default()).await.ok();
        if let Some(shown) = &shown {
            self.opened
                .has_added(&id_of(shown), time(&shown["created_at"]));
        }
        Ok(match (makes, shown) {
            (Makes::Issue, _) => Some(Reference {
                id: format!("issue:{}", made.id),
                ..made
            }),
            // The number the tool gives is that of the pull request as such.
            (_, Some(shown)) => Some(Reference {
                id: id_of(&shown),
                ..made
            }),
            (_, None) => None,
        })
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
        let given = &payload["arguments"];
        let number = payload["number"].as_str();
        let (found, more) = match number {
            None => {
                let query = [
                    ("creator", self.profile.login.as_str()),
                    ("state", "all"),
                    ("since", &since),
                    ("per_page", PAGE),
                ];
                let path = ["repos", owner, name, "issues"];
                self.list(&path, &query, 5).await?
            }
            Some(number) => {
                let query = [("since", since.as_str()), ("per_page", PAGE)];
                let path = ["repos", owner, name, "issues", number, "comments"];
                self.list(&path, &query, 10).await?
            }
        };
        if more {
            return Ok(None);
        }
        let creates = number.is_none();
        let twin = |one: &Value| {
            Some(Twin {
                reference: Reference {
                    id: match creates {
                        true => id_of(one),
                        false => format!("comment:{}", one["id"]),
                    },
                    link: one["html_url"].as_str().map(Into::into),
                },
                same: same_text(&one["body"], &given["body"])
                    && (!creates || same_text(&one["title"], &given["title"])),
                at: time(&one["created_at"])?,
            })
        };
        let theirs = found.iter().filter(|one| self.is_person(&one["user"]));
        Ok(Some(theirs.filter_map(twin).collect()))
    }

    /// Looks whether something whose answer was lost was done after all. What
    /// stands as it was wanted can be somebody else's doing, so that only what
    /// was made is looked for.
    pub(super) async fn find_done(
        &self,
        target: &Target,
        payload: &Value,
        mark: &str,
        taken: &[String],
        since: Timestamp,
    ) -> Result<Option<Reference>> {
        let mut known = self.known_tools().into_iter();
        let is_whole = known
            .find(|tool| payload["tool"] == tool.name)
            .zip(payload["arguments"].as_object())
            .and_then(|(tool, given)| tools::meaning(&tool, given))
            .is_some_and(|one| {
                one.is_one_request && matches!(one.makes, Makes::Issue | Makes::Comment)
            });
        if !is_whole {
            return Ok(None);
        }
        let since = self.access.get(&["user"], &[]).await?.at_the_service(since);
        let twins = self.twins_of(target, payload, since).await?;
        Ok(self.twins.sent(mark, twins, taken, since))
    }
}

pub(super) fn facts(meaning: &Meaning) -> Facts {
    Facts {
        only_reads: Some(meaning.reads),
        reaches_others: meaning.reaches_others,
        can_be_undone: meaning.can_be_undone,
    }
}

pub(super) fn payload_of(tool: &Tool, given: &Arguments) -> Value {
    json!({ "tool": tool.name, "arguments": given, "schema": shape(tool) })
}

/// Tells whether a tool still takes what it took.
fn shape(tool: &Tool) -> String {
    fingerprint(&[&tool.schema])
}

pub(super) fn text<'a>(given: &'a Arguments, field: &str) -> &'a str {
    given.get(field).and_then(Value::as_str).unwrap_or_default()
}

fn names(given: &Arguments, field: &str) -> Vec<String> {
    let list = given.get(field).and_then(Value::as_array);
    list.into_iter().flatten().map(string).collect()
}

pub(super) fn number(given: &Arguments, field: &str) -> Result<String> {
    // Without a fraction it is a whole number, however it is written.
    given
        .get(field)
        .and_then(|one| one.as_u64().or_else(|| one.as_f64().map(|one| one as u64)))
        .filter(|number| *number > 0 && given[field].as_f64() == Some(*number as f64))
        .map(|number| number.to_string())
        .ok_or_else(|| GateError::malformed(format!("`{field}` must be a whole number from 1")))
}

/// What a tool says it made. The tools differ in where they put it and in how
/// they call its link.
fn made_in(answer: &Value) -> Option<Reference> {
    let below = ["comment", "issue"].map(|name| &answer[name]);
    let made = below.into_iter().find(|made| made.is_object());
    let made = made.unwrap_or(answer);
    let id = match &made["id"] {
        Value::String(id) => id.clone(),
        id => id.as_u64()?.to_string(),
    };
    let is_plain = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    is_plain.then(|| Reference {
        id,
        link: ["html_url", "url"]
            .iter()
            .find_map(|name| made[name].as_str())
            .map(Into::into),
    })
}

/// What the text of an error says of the one request that was made: GitHub's
/// server writes `<method> <address>: <status> <words>` into it.
fn refusal(error: &Value) -> Trouble {
    let text = match error {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let status = ["POST ", "PATCH ", "PUT ", "DELETE "]
        .iter()
        .filter_map(|method| {
            let (_, address) = text.split_once(&format!("{method}http"))?;
            let (_, answer) = address.split_once(": ")?;
            answer.split(' ').next()?.parse().ok()
        })
        .next();
    match status {
        Some(status @ 400..500) => Trouble::of(status),
        _ => Trouble::Unclear,
    }
}

/// The fields of an issue in whose place this puts others.
fn replaced(tool: &str, given: &Arguments) -> Vec<&'static str> {
    let is_so = ["issue_write", "update_pull_request"].contains(&tool);
    let sent = REPLACED.iter().filter(|field| given.contains_key(**field));
    sent.copied().filter(|_| is_so).collect()
}

fn state_of(issue: &Value, fields: &[&str]) -> String {
    let values: Vec<&Value> = fields.iter().map(|field| &issue[*field]).collect();
    fingerprint(&values)
}

fn closes(tool: &str, given: &Arguments) -> bool {
    match tool {
        "merge_pull_request" | "update_issue_status" => true,
        _ => text(given, "state") == "closed",
    }
}

/// The state of all in an issue that this does not change. What is said below
/// it arrives by itself.
fn apart_from(tool: &str, given: &Arguments, issue: &Value) -> String {
    let mut fields = [VOLATILE, &replaced(tool, given)].concat();
    if given.contains_key("state") || closes(tool, given) {
        fields.extend(STATE);
    }
    if tool == "merge_pull_request" {
        fields.push("pull_request");
    }
    // The first of the assignees.
    if fields.contains(&"assignees") {
        fields.push("assignee");
    }
    if tool == "assign_copilot_to_issue" {
        fields.extend(["assignee", "assignees"]);
    }
    if given.contains_key("draft") {
        fields.push("draft");
    }
    state_without(issue, &fields)
}

fn stands_as_wanted(tool: &str, given: &Arguments, issue: &Value) -> bool {
    let all = |field: &str, key: &str| {
        let lower = |mut names: Vec<String>| {
            names
                .iter_mut()
                .for_each(|name| name.make_ascii_lowercase());
            names.sort();
            names
        };
        let there = issue[field].as_array().into_iter().flatten();
        lower(names(given, field)) == lower(there.map(|one| string(&one[key])).collect())
    };
    replaced(tool, given).into_iter().all(|field| match field {
        "title" | "body" => same_text(&given[field], &issue[field]),
        "labels" => all(field, "name"),
        "assignees" => all(field, "login"),
        _ => true,
    }) && (!given.contains_key("state") || given["state"] == issue["state"])
}

/// A member or a team, by the name GitHub knows them under.
fn called(name: &str) -> Who {
    Who {
        id: name.into(),
        name: None,
    }
}

/// GitHub's server leaves out whose team it is, and asks the one of that name
/// where the repository is.
fn check_teams(repo: &Repo, reviewers: &[String]) -> Result<()> {
    let [owner, _] = parts(&repo.target.name)?;
    let is_elsewhere = |one: &String| {
        one.split_once('/')
            .is_some_and(|(whose, _)| !whose.eq_ignore_ascii_case(owner))
    };
    match reviewers.iter().any(is_elsewhere) {
        true => Err(GateError::malformed(
            "a team can only review where the repository is its own organization's",
        )),
        false => Ok(()),
    }
}

/// Whom a text calls. One too many is named rather than one too few.
fn mentioned(text: &str) -> Vec<Who> {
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
            found.push(called(&name));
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
        assert_eq!(found, ["mika", "acme/printers", "jun"].map(called));
    }

    #[test]
    fn only_a_refusal_of_github_says_that_nothing_was_done() {
        let of = |text: &str| refusal(&text.into());
        let at = "https://api.github.com/repos/acme/press/issues";
        let said = |method: &str, status: &str| of(&format!("failed: {method} {at}: {status} []"));
        assert_eq!(said("POST", "404 Not Found"), Trouble::Refused("not_found"));
        assert_eq!(said("POST", "403 No"), Trouble::Refused("forbidden"));
        assert_eq!(said("POST", "502 Bad Gateway"), Trouble::Unclear);
        assert_eq!(said("POST", "408 Too late"), Trouble::Unclear);
        assert_eq!(said("GET", "404 Not Found"), Trouble::Unclear);
        assert_eq!(of("404 was the number of the house"), Trouble::Unclear);
        assert_eq!(of("failed: context deadline exceeded"), Trouble::Unclear);
    }
}
