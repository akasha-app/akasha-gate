//! What is new on GitHub, by the notifications of the person.

use super::access::is_about_the_key;
use super::{Hub, PAGE, Repo, closing_of, is_pull, parts, string, time, version_of};
use akasha_gate_connector::error::Result;
use akasha_gate_connector::polling::{Found, Look, Source, Window};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Change, Item, Target, Task};
use jiff::Timestamp;
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::Duration;

/// How many pages of notices, of 50 each, one look takes.
const NOTICES: usize = 4;
/// How many pages of what was said below one issue a look takes.
const SAID: usize = 10;

impl Source for Hub {
    fn account(&self) -> &str {
        &self.account
    }

    fn pace(&self) -> Duration {
        self.pace
    }

    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>> {
        Box::pin(async move {
            let since = window.map(|window| window.since().to_string());
            let mut query = vec![("all", "true"), ("per_page", "50")];
            query.extend(since.as_deref().map(|since| ("since", since)));
            let mut answer = self.access.get(&["notifications"], &query).await?;
            let mut look = Look::at(answer.now());
            look.wait = answer
                .header("x-poll-interval")
                .and_then(|wait| wait.parse().ok())
                .map_or(Duration::ZERO, Duration::from_secs);
            let Some(window) = window else {
                look.changes = self.look_at_boards(look.now).await;
                return Ok(look);
            };
            self.opened.looks_from(window);
            let mut notices = Vec::new();
            for page in 1.. {
                let next = super::next_page(&answer);
                notices.extend(answer.body.as_array().into_iter().flatten().cloned());
                let Some(next) = next else { break };
                if page >= NOTICES {
                    // They come latest first.
                    let oldest = notices.last().and_then(|one| time(&one["updated_at"]));
                    look.skip(oldest.and_then(|oldest| window.missing_before(oldest)));
                    break;
                }
                answer = self.access.follow(&next).await?;
            }
            let mut seen = BTreeSet::new();
            for notice in &notices {
                let key = format!(
                    "{}@{}",
                    string(&notice["id"]),
                    string(&notice["updated_at"])
                );
                if !self.opened.knows(&key) {
                    let mut found = self.open_notice(notice, window, &key).await?;
                    // Its time has whole seconds, and this one may not be over.
                    let at = time(&notice["updated_at"]);
                    found.unsettled = at.is_some_and(|at| at >= look.now);
                    self.opened.keep(key.clone(), found);
                }
                seen.insert(key);
            }
            self.opened.hand_over(&mut look, window, &seen);
            let on_boards = self.look_at_boards(look.now).await;
            look.changes.extend(on_boards);
            Ok(look)
        })
    }

    fn is_kept(&self) {
        self.opened.is_kept();
        self.followed.is_kept();
    }
}

impl Hub {
    /// Finds what a notice is about.
    async fn open_notice(&self, notice: &Value, window: &Window, key: &str) -> Result<Found> {
        let Some(at) = time(&notice["updated_at"]).filter(|at| window.is_new(*at)) else {
            return Ok(Found::default());
        };
        let target = Repo::of(&notice["repository"])?.target;
        let subject = &notice["subject"];
        let reason = string(&notice["reason"]);
        let about = About {
            for_person: [
                "assign",
                "mention",
                "review_requested",
                "team_mention",
                "approval_requested",
            ]
            .contains(&reason.as_str()),
            reason,
            target,
            at,
        };
        let numbered = ["Issue", "PullRequest"].contains(&string(&subject["type"]).as_str());
        let number = subject["url"]
            .as_str()
            .filter(|_| numbered)
            .and_then(|address| self.access.path_of(address))
            .and_then(|path| path.last().cloned());
        if let Some(number) = number {
            match self.open_issue(&about, &number, window, key).await {
                Ok(found) => return Ok(found),
                // It has to be read again once there is another key.
                Err(trouble) if is_about_the_key(&trouble) => return Err(trouble.into()),
                // It is gone or closed to the person, and the notice stays.
                Err(Trouble::Refused(_)) => {}
                Err(Trouble::Unclear) if self.opened.gives_up_on(key) => {}
                Err(trouble) => return Err(trouble.into()),
            }
        }
        let id = format!("notice:{}", string(&notice["id"]));
        let item = Item {
            kind: snake(&string(&subject["type"])),
            title: string(&subject["title"]),
            link: notice["repository"]["html_url"].as_str().map(Into::into),
            id: id.clone(),
            ..Item::default()
        };
        let change = about.change(format!("{id}@{at}"), at, "changed", &item);
        Ok(Found {
            item: id,
            updated: None,
            changes: vec![change],
            cut_short: false,
            unsettled: false,
        })
    }

    async fn open_issue(
        &self,
        about: &About,
        number: &str,
        window: &Window,
        key: &str,
    ) -> Result<Found, Trouble> {
        let repo = about.target.name.as_str();
        let [owner, name] = parts(repo).map_err(|_| Trouble::Refused("strange_name"))?;
        let below = |kind, list| ["repos", owner, name, kind, number, list];
        let path = ["repos", owner, name, "issues", number];
        let issue = self.access.get(&path, &[]).await?.body;
        let item = self.item(repo, &issue);
        // What is a little older than news can be why the issue changed.
        let since = window.explained_since().to_string();
        let query = [("per_page", PAGE), ("since", since.as_str())];
        let mut said = Vec::new();
        let (comments, mut missing) = self
            .list(&below("issues", "comments"), &query, SAID)
            .await?;
        said.extend(comments.into_iter().map(|one| ("comment", one)));
        if is_pull(&issue) {
            let (on_code, cut) = self.list(&below("pulls", "comments"), &query, SAID).await?;
            missing |= cut;
            said.extend(on_code.into_iter().map(|one| ("code_comment", one)));
            let path = below("pulls", "reviews");
            let (reviews, cut) = self.list(&path, &query[..1], SAID).await?;
            missing |= cut;
            said.extend(reviews.into_iter().map(|one| ("review", one)));
        }

        let mut changes = Vec::new();
        let updated = time(&issue["updated_at"]);
        let mut reasons = self.opened.reasons(&item.id, key, updated, window);
        if let Some(at) = reasons.note(time(&issue["created_at"])) {
            let mut made = about.change(format!("{}:created", item.id), at, "created", &item);
            self.sign(&mut made, &issue["user"], &issue);
            made.link = item.link.clone();
            made.own = Some(item.id.clone());
            changes.push(made);
        }
        for (kind, one) in said {
            let review = kind == "review";
            let at = time(&one[if review { "submitted_at" } else { "created_at" }]);
            let what = match one["state"].as_str() {
                Some("APPROVED") if review => "approved",
                Some("CHANGES_REQUESTED") if review => "changes_requested",
                _ if review => "reviewed",
                _ => "commented",
            };
            let Some(at) = reasons.note(at) else { continue };
            // GitHub makes one around every comment on code.
            if what == "reviewed" && string(&one["body"]).is_empty() {
                continue;
            }
            let id = format!("{kind}:{}", one["id"]);
            let mut change = about.change(id.clone(), at, what, &item);
            self.sign(&mut change, &one["user"], &one);
            change.link = one["html_url"].as_str().map(Into::into);
            change.own = Some(id);
            changes.push(change);
        }
        if let Some(at) = reasons.note(time(&issue["closed_at"])) {
            let closing = closing_of(&issue);
            let mut change = about.change(closing.clone(), at, "changed", &item);
            self.sign(&mut change, &issue["closed_by"], &Value::Null);
            change.link = item.link.clone();
            change.own = Some(closing);
            changes.push(change);
        }
        let beyond = updated.filter(|at| reasons.leave_open(*at));
        // What GitHub tells of without changing the issue, such as a wish for a
        // review.
        if beyond.is_some() || reasons.is_empty() {
            let at = beyond.unwrap_or(about.at);
            let id = format!("{}:changed@{at}", item.id);
            let mut change = about.change(id, at, "changed", &item);
            change.link = item.link.clone();
            change.own = beyond
                .filter(|_| !reasons.is_mixed())
                .map(|_| version_of(&issue));
            changes.push(change);
        }
        Ok(Found {
            item: item.id,
            updated,
            changes,
            cut_short: missing,
            unsettled: false,
        })
    }

    /// Adds who did it and what they wrote.
    fn sign(&self, change: &mut Change, user: &Value, thing: &Value) {
        change.user = user["id"].as_u64().map(|id| id.to_string());
        change.user_name = user["login"].as_str().map(Into::into);
        change.by = self.who(user, thing);
        change.text = string(&thing["body"]);
    }
}

/// What a notice says about everything found through it.
struct About {
    target: Target,
    at: Timestamp,
    reason: String,
    for_person: bool,
}

impl About {
    fn change(&self, id: String, at: Timestamp, what: &str, item: &Item) -> Change {
        Change {
            id,
            at,
            what: what.into(),
            item: item.clone(),
            target: self.target.clone(),
            user: None,
            user_name: None,
            by: None,
            text: String::new(),
            link: None,
            for_person: self.for_person,
            reason: Some(self.reason.clone()).filter(|reason| !reason.is_empty()),
            own: None,
            changed: Vec::new(),
            fields: Vec::new(),
        }
    }
}

/// `CheckSuite` as `check_suite`.
fn snake(name: &str) -> String {
    let mut snake = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.extend(letter.to_lowercase());
    }
    snake
}
