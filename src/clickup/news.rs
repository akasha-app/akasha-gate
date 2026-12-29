//! What is new on ClickUp: every task that was changed is opened.

use super::{Hub, id_of, items, state_of, string, time, value_text, version_at, version_of};
use crate::error::Result;
use crate::polling::{Found, Look, Source, Window};
use crate::rest::Trouble;
use crate::service::{Change, Target, Task};
use jiff::Timestamp;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How many pages of tasks, of 100 each, one look takes of a workspace.
const TASKS: usize = 5;
/// How many pages of the comments of one task a look takes.
const COMMENTS: usize = 4;
/// Into how many of its threads, which is as many as a page has. Each takes a
/// call.
const THREADS: usize = 25;

impl Source for Hub {
    fn account(&self) -> &str {
        &self.account
    }

    fn pace(&self) -> Duration {
        self.pace
    }

    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>> {
        Box::pin(async move {
            let teams = self.rest.get(&["team"], &[]).await?;
            let mut look = Look::at(teams.now());
            let Some(window) = window else {
                return Ok(look);
            };
            self.opened.looks_from(window);
            let mut seen = BTreeSet::new();
            for team in items(&teams.body["teams"]) {
                // It is not told whether that very moment counts.
                let since = (window.since().as_millisecond() - 1).to_string();
                let mut times = Vec::new();
                for page in 0.. {
                    if page == TASKS {
                        // ClickUp does not say which end they begin at.
                        look.skip(match times.first() >= times.last() {
                            true => times.last().and_then(|at| window.missing_before(*at)),
                            false => Some((window.since(), look.now)),
                        });
                        break;
                    }
                    let number = page.to_string();
                    let query = [
                        ("order_by", "updated"),
                        ("subtasks", "true"),
                        ("include_closed", "true"),
                        ("include_markdown_description", "true"),
                        ("date_updated_gt", &since),
                        ("page", &number),
                    ];
                    let path = ["team", &string(&team["id"]), "task"];
                    let found = self.rest.get(&path, &query).await?.body;
                    let tasks: Vec<&Value> = items(&found["tasks"]).collect();
                    let mut lists = BTreeMap::new();
                    for task in &tasks {
                        let key = version_of(task);
                        times.extend(time(&task["date_updated"]));
                        if !self.opened.knows(&key) {
                            let item = id_of(task);
                            if self.opened.is_acting(&item) {
                                continue;
                            }
                            let found = self.open_task(task, window, &key, &mut lists).await?;
                            // The next look tells what came of it.
                            if self.opened.is_acting(&item) {
                                continue;
                            }
                            self.opened.keep(key.clone(), found);
                        }
                        seen.insert(key);
                    }
                    if tasks.len() < 100 {
                        break;
                    }
                }
            }
            self.opened.hand_over(&mut look, window, &seen);
            Ok(look)
        })
    }

    fn is_kept(&self) {
        self.opened.is_kept();
    }
}

struct Whole {
    task: Value,
    target: Target,
    said: Vec<Value>,
    missing: bool,
}

impl Hub {
    async fn open_task(
        &self,
        task: &Value,
        window: &Window,
        key: &str,
        lists: &mut BTreeMap<String, Option<Target>>,
    ) -> Result<Found> {
        let updated = self.last_changed(task, key).await?;
        let Whole {
            task: shown,
            target,
            said,
            missing,
        } = match self.look_into(task, window, lists).await {
            Ok(whole) => whole,
            Err(Trouble::Unclear) if self.opened.gives_up_on(key) => {
                let id = |list: &Value| format!("list:{}", string(&list["id"]));
                let unknown = items(&task["locations"]).map(|list| (id(list), None));
                Whole {
                    task: task.clone(),
                    target: self.target_among(task, &mut unknown.collect()).await?,
                    said: Vec::new(),
                    missing: true,
                }
            }
            Err(trouble) => return Err(trouble.into()),
        };
        let item = self.item(&shown);
        let is_theirs = item.assignees.iter().any(|one| one.is_the_person);
        let mut changes = Vec::new();
        let mut reasons = self.opened.reasons(&item.id, key, updated, window);
        let change = |id: String, at, what: &str, user: &Value| {
            let reason = is_theirs.then(|| "assignee".to_owned());
            Change {
                id,
                at,
                what: what.into(),
                item: item.clone(),
                target: target.clone(),
                user: user["id"].as_i64().map(|id| id.to_string()),
                user_name: user["username"].as_str().map(Into::into),
                by: self.who(user),
                text: String::new(),
                link: item.link.clone(),
                for_person: is_theirs,
                reason,
                own: None,
            }
        };
        if let Some(at) = reasons.note(time(&task["date_created"])) {
            let id = format!("{}:created", item.id);
            changes.push(Change {
                text: string(&shown["markdown_description"]),
                own: Some(item.id.clone()),
                ..change(id, at, "created", &task["creator"])
            });
        }
        for comment in said {
            let Some(at) = reasons.note(time(&comment["date"])) else {
                continue;
            };
            let id = format!("comment:{}", value_text(&comment["id"]));
            let text = string(&comment["comment_text"]);
            let mut one = change(id.clone(), at, "commented", &comment["user"]);
            let calls = [
                (text.contains(&format!("@{}", self.profile.name)), "mention"),
                (self.is_person(&comment["assignee"]), "assigned_comment"),
            ];
            if let Some((_, why)) = calls.into_iter().find(|(calls, _)| *calls) {
                one.for_person = true;
                one.reason = Some(why.into());
            }
            one.text = text;
            one.own = Some(id);
            changes.push(one);
        }
        if let Some(at) = updated.filter(|at| reasons.leave_open(*at)) {
            let id = format!("{}:changed@{}", item.id, at.as_millisecond());
            changes.push(Change {
                own: (!reasons.is_mixed()).then(|| version_at(&item.id, updated)),
                ..change(id, at, "changed", &Value::Null)
            });
        }
        Ok(Found {
            item: item.id.clone(),
            updated,
            changes,
            cut_short: missing,
            unsettled: false,
        })
    }

    /// When a task was last changed, which ClickUp may say was updated since.
    async fn last_changed(&self, task: &Value, key: &str) -> Result<Option<Timestamp>, Trouble> {
        let updated = time(&task["date_updated"]);
        let item = id_of(task);
        let Some(left) = self.opened.left_before(&item, updated) else {
            return Ok(updated);
        };
        // A list shows a task another way than this does.
        match self.task(&string(&task["id"])).await {
            Ok(whole) => {
                let there = time(&whole["date_updated"]).max(updated);
                let state = state_of(&whole);
                let changed = self.opened.last_changed(&item, &left, &state, there)?;
                // The next look tells of what came after this one listed it.
                Ok(match there > updated {
                    true if left.is_known() => Some(left.at()),
                    true => updated,
                    false => changed,
                })
            }
            Err(Trouble::Refused(_)) => Ok(updated),
            Err(Trouble::Unclear) if self.opened.gives_up_on(key) => Ok(updated),
            Err(trouble) => Err(trouble),
        }
    }

    /// A task with what was said about it. The texts and the place are of one
    /// moment, after the comments were read: it can be moved out of sight or
    /// into it, and changed then.
    async fn look_into(
        &self,
        task: &Value,
        window: &Window,
        lists: &mut BTreeMap<String, Option<Target>>,
    ) -> Result<Whole, Trouble> {
        let (said, missing) = match self.said_lately(task, window).await {
            Ok(said) => said,
            // It is gone meanwhile, or closed to the person.
            Err(Trouble::Refused(_)) => (Vec::new(), false),
            Err(trouble) => return Err(trouble),
        };
        if !said.is_empty() {
            match self.task(&string(&task["id"])).await {
                Ok(task) => {
                    return Ok(Whole {
                        target: self.target_of(&task).await?,
                        task,
                        said,
                        missing,
                    });
                }
                Err(Trouble::Refused(_)) => {}
                Err(trouble) => return Err(trouble),
            }
        }
        Ok(Whole {
            task: task.clone(),
            target: self.target_among(task, lists).await?,
            said: Vec::new(),
            missing,
        })
    }

    /// The comments that can be new, with the replies to what was said before,
    /// and whether there are more.
    async fn said_lately(
        &self,
        task: &Value,
        window: &Window,
    ) -> Result<(Vec<Value>, bool), Trouble> {
        let id = string(&task["id"]);
        let since = Some(window.explained_since());
        let (comments, mut missing) = self.comments(&id, COMMENTS, since).await?;
        let mut said = Vec::new();
        let is_thread = |one: &&Value| value_text(&one["reply_count"]) != "0";
        let threads: Vec<&Value> = comments.iter().filter(is_thread).collect();
        missing |= threads.len() > THREADS;
        for comment in threads.into_iter().take(THREADS) {
            said.extend(self.replies(comment).await?);
        }
        said.extend(comments);
        said.retain(|one| time(&one["date"]).is_some_and(|at| window.explains(at)));
        Ok((said, missing))
    }
}
