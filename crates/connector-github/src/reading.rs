//! What is read from GitHub.

use super::{Hub, Known, PAGE, Repo, is_pull, parts, string, time};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input::Fields;
use akasha_gate_connector::service::{Facts, May, Plan, Target};
use serde_json::{Value, json};

/// How many pages of what was said below an issue are read at once.
const PAGES: usize = 5;

impl Hub {
    pub(super) async fn plan_reading(&self, action: &str, input: &Value) -> Result<Plan> {
        let known: &[&str] = match action {
            "notifications.list" => &["unread"],
            "repositories.list" => &["page"],
            "issues.list" => &["in", "state", "assignee", "labels", "page"],
            "issues.search" => &["in", "query", "kind", "page"],
            "comments.list" => &["in", "number", "since"],
            _ => &["in", "number"],
        };
        let fields = Fields::of(input, known)?;
        let mut payload = json!({ "page": fields.number("page", 1)?.to_string() });
        let mut words = "";
        let one = known.contains(&"number");
        let target = match fields.get("in") {
            Some(name) => self.find_target(name).await?,
            None if one => return Err(GateError::malformed("input needs `in`")),
            None => Target {
                name: "GitHub".into(),
                ..Target::default()
            },
        };
        if one {
            check_repo(&target)?;
            fields.need("number")?;
            payload["number"] = fields.number("number", 1)?.to_string().into();
        }
        match action {
            "notifications.list" => {
                payload["unread"] = fields.choice("unread", &["true", "false"])?.into();
            }
            "issues.list" => {
                payload["state"] = fields.choice("state", &["open", "closed", "all"])?.into();
                payload["labels"] = fields.names("labels").join(",").into();
                if let Some(who) = fields.get("assignee") {
                    if target.id.is_empty() {
                        return Err(GateError::malformed(
                            "assignee needs `in`; without it the list holds what is assigned \
                             to the person",
                        ));
                    }
                    payload["assignee"] = who.into();
                }
                if !target.id.is_empty() {
                    check_repo(&target)?;
                }
            }
            "issues.search" => {
                words = fields.need("query")?;
                payload["kind"] = fields.choice("kind", &["issue", "pull_request"])?.into();
            }
            "comments.list" => {
                if let Some(since) = fields.get("since") {
                    let since = time(&since.into()).ok_or_else(|| {
                        GateError::malformed("since must be a time such as 2026-12-21T09:00:00Z")
                    })?;
                    payload["since"] = since.to_string().into();
                }
            }
            _ => {}
        }
        Ok(Plan {
            action: action.into(),
            target,
            thread: None,
            reach: None,
            facts: Facts {
                only_reads: true,
                reaches_others: Some(false),
                can_be_undone: Some(true),
            },
            summary: "Read".into(),
            notifies: Vec::new(),
            shows: words.into(),
            payload,
            editable: false,
        })
    }

    pub(super) async fn carry_out_reading(&self, plan: &Plan, may: &May<'_>) -> Result<Value> {
        let repo = plan.target.name.as_str();
        let number = plan.payload["number"].as_str().unwrap_or_default();
        match plan.action.as_str() {
            "notifications.list" => self.notifications(&plan.payload, may).await,
            "repositories.list" => self.repositories(&plan.payload, may).await,
            "issues.list" => self.issues(&plan.target, &plan.payload, may).await,
            "issues.search" => self.search(plan, may).await,
            "issue.get" => {
                let issue = self.issue(repo, number).await?;
                Ok(json!({ "issue": self.whole(repo, &issue) }))
            }
            "pull.get" => self.pull(repo, number).await,
            "comments.list" => self.comments(repo, number, &plan.payload).await,
            _ => Err(GateError::UnknownAction),
        }
    }

    async fn notifications(&self, payload: &Value, may: &May<'_>) -> Result<Value> {
        let all = match payload["unread"] == "true" {
            true => "false",
            false => "true",
        };
        let query = [("all", all), ("per_page", "50")];
        let (threads, more) = self.list(&["notifications"], &query, 1).await?;
        let mut found = Vec::new();
        for thread in threads {
            let target = Repo::of(&thread["repository"])?.target;
            if !may(&target)? {
                continue;
            }
            let subject = &thread["subject"];
            // The last part of an address is the number only for these.
            let numbered = ["Issue", "PullRequest"].contains(&string(&subject["type"]).as_str());
            let address = subject["url"].as_str().filter(|_| numbered);
            found.push(json!({
                "in": target.name, "number": address.and_then(|url| url.rsplit('/').next()),
                "type": subject["type"], "title": subject["title"],
                "reason": thread["reason"], "unread": thread["unread"],
                "updated": thread["updated_at"],
            }));
        }
        Ok(json!({ "notifications": found, "more": more }))
    }

    async fn repositories(&self, payload: &Value, may: &May<'_>) -> Result<Value> {
        let page = payload["page"].as_str().unwrap_or("1");
        let query = [("sort", "pushed"), ("per_page", PAGE), ("page", page)];
        let (repos, more) = self.list(&["user", "repos"], &query, 1).await?;
        let mut found = Vec::new();
        for shown in repos {
            let repo = Repo::of(&shown)?;
            if may(&repo.target)? {
                found.push(json!({
                    "name": repo.target.name, "private": repo.private,
                    "archived": shown["archived"], "description": shown["description"],
                    "may_write": repo.push, "link": shown["html_url"],
                }));
            }
        }
        Ok(json!({ "repositories": found, "more": more }))
    }

    async fn issues(&self, target: &Target, payload: &Value, may: &May<'_>) -> Result<Value> {
        let text = |field: &str| payload[field].as_str().filter(|text| !text.is_empty());
        let mut query = vec![
            ("sort", "updated"),
            ("per_page", PAGE),
            ("page", text("page").unwrap_or("1")),
            ("state", text("state").unwrap_or("open")),
        ];
        query.extend(text("labels").map(|labels| ("labels", labels)));
        query.extend(text("assignee").map(|who| ("assignee", who)));
        let (issues, more) = match target.id.is_empty() {
            true => {
                query.push(("filter", "assigned"));
                self.list(&["issues"], &query, 1).await?
            }
            false => {
                let [owner, name] = parts(&target.name)?;
                let path = ["repos", owner, name, "issues"];
                self.list(&path, &query, 1).await?
            }
        };
        let mut found = Vec::new();
        for issue in issues {
            let target = match target.id.is_empty() {
                true => Repo::of(&issue["repository"])?.target,
                false => target.clone(),
            };
            if may(&target)? {
                found.push(self.brief(&target.name, &issue));
            }
        }
        Ok(json!({ "issues": found, "more": more }))
    }

    async fn search(&self, plan: &Plan, may: &May<'_>) -> Result<Value> {
        let Plan {
            target,
            payload,
            shows,
            ..
        } = plan;
        let kind = match payload["kind"] == "pull_request" {
            true => "is:pull-request",
            false => "is:issue",
        };
        let scope = match target.id.split_once(':') {
            Some(("repo", _)) => format!(" repo:{}", target.name),
            Some(_) => format!(" user:{}", target.name),
            None => String::new(),
        };
        let asked = format!("{shows} {kind}{scope}");
        let page = payload["page"].as_str().unwrap_or("1");
        let query = [("q", asked.as_str()), ("per_page", "30"), ("page", page)];
        let found = self.rest.get(&["search", "issues"], &query).await?;
        let more = super::next_page(&found).is_some();
        let mut known = Known::default();
        let mut items = Vec::new();
        for issue in found.body["items"].as_array().into_iter().flatten() {
            // How many were found in all could tell of what is kept back.
            if let Some(target) = known.readable(self, &issue["repository_url"], may).await? {
                items.push(self.brief(&target.name, issue));
            }
        }
        Ok(json!({ "issues": items, "more": more }))
    }

    async fn pull(&self, repo: &str, number: &str) -> Result<Value> {
        let issue = self.issue(repo, number).await?;
        if !is_pull(&issue) {
            return Err(GateError::malformed(
                "this is no pull request; use issue.get",
            ));
        }
        let [owner, name] = parts(repo)?;
        let path = ["repos", owner, name, "pulls", number];
        let pull = self.rest.get(&path, &[]).await?.body;
        let mut shown = self.whole(repo, &issue);
        shown["from"] = pull["head"]["ref"].clone();
        shown["into"] = pull["base"]["ref"].clone();
        shown["draft"] = pull["draft"].clone();
        shown["merged"] = pull["merged"].clone();
        shown["mergeable"] = pull["mergeable_state"].clone();
        shown["changed_files"] = pull["changed_files"].clone();
        let reviewers = pull["requested_reviewers"].as_array().into_iter().flatten();
        shown["reviewers"] = reviewers.map(|user| user["login"].clone()).collect();
        Ok(json!({ "pull_request": shown }))
    }

    /// Everything said below an issue or a pull request, oldest first.
    async fn comments(&self, repo: &str, number: &str, payload: &Value) -> Result<Value> {
        let issue = self.issue(repo, number).await?;
        let [owner, name] = parts(repo)?;
        let since = payload["since"].as_str();
        let mut query = vec![("per_page", PAGE)];
        query.extend(since.map(|since| ("since", since)));
        let path = ["repos", owner, name, "issues", number, "comments"];
        let (comments, mut more) = self.list(&path, &query, PAGES).await?;
        let mut found: Vec<Value> = comments
            .iter()
            .map(|one| self.said("comment", one))
            .collect();
        if is_pull(&issue) {
            let path = ["repos", owner, name, "pulls", number, "comments"];
            let (on_code, cut) = self.list(&path, &query, PAGES).await?;
            more |= cut;
            found.extend(on_code.iter().map(|one| {
                let mut said = self.said("comment_on_code", one);
                said["file"] = one["path"].clone();
                said["line"] = one["line"].clone();
                said
            }));
            let path = ["repos", owner, name, "pulls", number, "reviews"];
            let (reviews, cut) = self.list(&path, &[("per_page", PAGE)], PAGES).await?;
            more |= cut;
            let since = since.and_then(|since| since.parse().ok());
            let reviews = reviews
                .iter()
                .filter(|one| time(&one["submitted_at"]) >= since)
                .map(|one| {
                    let mut said = self.said("review", one);
                    said["at"] = one["submitted_at"].clone();
                    said["verdict"] = string(&one["state"]).to_lowercase().into();
                    said
                });
            found.extend(reviews);
        }
        found.sort_by_key(|one| time(&one["at"]));
        Ok(json!({ "comments": found, "more": more }))
    }

    fn said(&self, kind: &str, one: &Value) -> Value {
        json!({
            "kind": kind, "at": one["created_at"], "user": one["user"]["login"],
            "is_the_person": self.is_person(&one["user"]), "text": one["body"],
            "link": one["html_url"],
        })
    }

    fn brief(&self, repo: &str, issue: &Value) -> Value {
        let mut shown = json!(self.item(repo, issue));
        let labels = issue["labels"].as_array().into_iter().flatten();
        shown["labels"] = labels.map(|label| label["name"].clone()).collect();
        shown["in"] = repo.into();
        shown["number"] = issue["number"].clone();
        shown["user"] = issue["user"]["login"].clone();
        shown["created"] = issue["created_at"].clone();
        shown["updated"] = issue["updated_at"].clone();
        shown
    }

    fn whole(&self, repo: &str, issue: &Value) -> Value {
        let mut shown = self.brief(repo, issue);
        shown["text"] = issue["body"].clone();
        shown["comments"] = issue["comments"].clone();
        shown["closed_at"] = issue["closed_at"].clone();
        shown["closed_as"] = issue["state_reason"].clone();
        shown
    }
}

pub(super) fn check_repo(target: &Target) -> Result<()> {
    match target.id.starts_with("repo:") {
        true => Ok(()),
        false => Err(GateError::malformed(
            "in must name a repository, such as acme/press",
        )),
    }
}
